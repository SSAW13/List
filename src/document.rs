use crate::text;
use anyhow::{Context, Result, bail, ensure};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};
use serde::{Deserialize, Serialize};
use std::{
    fmt::Write as _,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mark(pub String, pub String, pub Vec<Vec<f32>>, pub String);
impl Mark {
    pub fn rgb(&self) -> [u8; 3] {
        let n = u32::from_str_radix(self.1.trim_start_matches('#'), 16).unwrap_or(0);
        [(n >> 16) as u8, (n >> 8) as u8, n as u8]
    }
    fn valid(&self) -> bool {
        let len = match self.0.as_str() {
            "highlight" | "text" => 4,
            "stripe" | "pen" => 2,
            _ => return false,
        };
        !self.2.is_empty()
            && self
                .2
                .iter()
                .all(|v| v.len() == len && v.iter().all(|x| x.abs() < 1e7))
    }
    fn draw(&self, out: &mut String) {
        let [r, g, b] = self.rgb().map(|n| n as f32 / 255.);
        writeln!(out, "q {r} {g} {b} rg {r} {g} {b} RG").unwrap();
        match self.0.as_str() {
            "text" => {
                let a = &self.2[0];
                for (i, line) in self.3.lines().enumerate() {
                    writeln!(
                        out,
                        "BT /F 16 Tf 1 0 0 -1 {} {} Tm <{}> Tj ET",
                        a[0],
                        a[1] + 15. + 19. * i as f32,
                        text::hex(line)
                    )
                    .unwrap();
                }
            }
            "highlight" => {
                out.push_str("/Alpha gs\n");
                for v in &self.2 {
                    writeln!(out, "{} {} {} {} re f", v[0], v[1], v[2], v[3]).unwrap();
                }
            }
            _ => {
                out.push_str(if self.0 == "stripe" {
                    "/Alpha gs 12 w "
                } else {
                    "2 w "
                });
                out.push_str("1 J 1 j\n");
                for (i, v) in self.2.iter().enumerate() {
                    writeln!(out, "{} {} {}", v[0], v[1], if i == 0 { "m" } else { "l" }).unwrap();
                }
                out.push_str("S\n");
            }
        }
        out.push_str("Q\n");
    }
}

fn word(path: &Path) -> Result<Vec<u8>> {
    let tmp = tempfile::tempdir()?;
    let mut office = PathBuf::from("soffice");
    if cfg!(windows) {
        for key in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(key) {
                let file = PathBuf::from(dir).join("LibreOffice/program/soffice.com");
                if file.exists() {
                    office = file;
                    break;
                }
            }
        }
    }
    let profile = tmp
        .path()
        .join("profile")
        .to_string_lossy()
        .replace('\\', "/")
        .replace('%', "%25")
        .replace(' ', "%20")
        .replace('#', "%23");
    let uri = if cfg!(windows) { "file:///" } else { "file://" };
    let mut child = Command::new(office)
        .arg(format!("-env:UserInstallation={uri}{profile}"))
        .args(["--headless", "--convert-to", "pdf", "--outdir"])
        .arg(tmp.path())
        .arg(path)
        .spawn()
        .context("Для Word установите LibreOffice Writer")?;
    let start = Instant::now();
    while child.try_wait()?.is_none() {
        if start.elapsed() > Duration::from_secs(90) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("LibreOffice не отвечает")
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    let mut file = path.file_stem().unwrap_or_default().to_owned();
    file.push(".pdf");
    fs::read(tmp.path().join(file)).context("LibreOffice не смог открыть документ")
}

fn inherited<'a>(doc: &'a Document, mut id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    for _ in 0..64 {
        let dict = doc.get_dictionary(id).ok()?;
        if let Ok(value) = dict.get_deref(key, doc) {
            return Some(value);
        }
        id = dict.get(b"Parent").ok()?.as_reference().ok()?;
    }
    None
}
fn sub(doc: &Document, d: &Dictionary, key: &[u8]) -> Dictionary {
    d.get_deref(key, doc)
        .and_then(Object::as_dict)
        .cloned()
        .unwrap_or_default()
}
fn resources(doc: &Document, id: ObjectId) -> Dictionary {
    inherited(doc, id, b"Resources")
        .and_then(|v| v.as_dict().ok())
        .cloned()
        .unwrap_or_default()
}
fn restore(doc: &mut Document, id: ObjectId) -> (Vec<Mark>, Option<ObjectId>) {
    let xs = sub(doc, &resources(doc, id), b"XObject");
    let mut marks = vec![];
    let mut layer = None;
    for (key, value) in &xs {
        if !(key.starts_with(b"fzFrm") || key.starts_with(b"ListNotes")) {
            continue;
        }
        let Ok(stream) = value
            .as_reference()
            .and_then(|r| doc.get_object_mut(r))
            .and_then(Object::as_stream_mut)
        else {
            continue;
        };
        let Ok(data) = stream.dict.get(b"ListViewerV1").and_then(Object::as_str) else {
            continue;
        };
        let Ok(items) = serde_json::from_slice::<Vec<Mark>>(data) else {
            continue;
        };
        if items.is_empty() || !items.iter().all(Mark::valid) {
            continue;
        }
        layer = stream.dict.get(b"OC").and_then(Object::as_reference).ok();
        stream.set_plain_content(b"q Q".to_vec());
        stream.dict.remove(b"ListViewerV1");
        stream.dict.set("Resources", dictionary! {});
        marks.extend(items);
    }
    (marks, layer)
}

fn add_layer(doc: &mut Document) -> Result<ObjectId> {
    let id = doc.add_object(dictionary! {"Type"=>"OCG","Name"=>lopdf::text_string("Пометки")});
    let mut props = sub(doc, doc.catalog()?, b"OCProperties");
    let mut config = sub(doc, &props, b"D");
    for (d, key) in [(&mut props, "OCGs"), (&mut config, "Order")] {
        let mut list = d
            .get_deref(key.as_bytes(), doc)
            .and_then(Object::as_array)
            .cloned()
            .unwrap_or_default();
        list.push(id.into());
        d.set(key, list);
    }
    let mut on = config
        .get_deref(b"ON", doc)
        .and_then(Object::as_array)
        .cloned()
        .unwrap_or_default();
    on.push(id.into());
    config.set("ON", on);
    props.set("D", config);
    doc.catalog_mut()?.set("OCProperties", props);
    Ok(id)
}

fn overlay(
    doc: &mut Document,
    id: ObjectId,
    marks: &[Mark],
    layer: ObjectId,
    font: Option<ObjectId>,
) -> Result<()> {
    let bounds = |key: &[u8]| -> Option<[f32; 4]> {
        let a = inherited(doc, id, key)?.as_array().ok()?;
        let mut b = [0.; 4];
        for (i, v) in b.iter_mut().enumerate() {
            *v = doc.dereference(a.get(i)?).ok()?.1.as_float().ok()?
        }
        Some(b)
    };
    let [x, y, r, t] = bounds(b"CropBox")
        .or_else(|| bounds(b"MediaBox"))
        .context("Размер страницы не задан")?;
    let rot = inherited(doc, id, b"Rotate")
        .and_then(|v| v.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    let matrix = match rot {
        90 => format!("0 1 1 0 {x} {y}"),
        180 => format!("-1 0 0 1 {r} {y}"),
        270 => format!("0 -1 -1 0 {r} {t}"),
        _ => format!("1 0 0 -1 {x} {t}"),
    };
    let mut commands = format!("q {matrix} cm\n");
    for mark in marks {
        mark.draw(&mut commands)
    }
    commands.push_str("Q\n");
    let mut res = dictionary! {"ExtGState"=>dictionary!{"Alpha"=>dictionary!{"ca"=>0.4,"CA"=>0.4}}};
    if let Some(font) = font {
        res.set("Font", dictionary! {"F"=>font})
    }
    let form=doc.add_object(Stream::new(dictionary!{"Type"=>"XObject","Subtype"=>"Form","BBox"=>vec![x.into(),y.into(),r.into(),t.into()],"Resources"=>res,"OC"=>layer,"ListViewerV1"=>Object::string_literal(serde_json::to_vec(marks)?)},commands.into_bytes()));
    let mut res = resources(doc, id);
    let mut xs = sub(doc, &res, b"XObject");
    let mut name = format!("ListNotes{}", form.0);
    while xs.has(name.as_bytes()) {
        name.push('x')
    }
    xs.set(name.as_bytes(), form);
    res.set("XObject", xs);
    let mut streams = vec![Object::Reference(
        doc.add_object(Stream::new(dictionary! {}, b"q\n".to_vec())),
    )];
    streams.extend(doc.get_page_contents(id).into_iter().map(Object::Reference));
    streams.push(
        doc.add_object(Stream::new(
            dictionary! {},
            format!("\nQ q /{name} Do Q\n").into_bytes(),
        ))
        .into(),
    );
    let page = doc.get_object_mut(id)?.as_dict_mut()?;
    page.set("Resources", res);
    page.set("Contents", streams);
    Ok(())
}

pub struct File {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub marks: Vec<Vec<Mark>>,
    pub saved: Vec<Vec<Mark>>,
    layer: Option<ObjectId>,
    base: Document,
}
impl File {
    pub fn open(path: PathBuf) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let mut doc = match ext.as_str() {
            "pdf" => Document::load(&path)?,
            "doc" | "docx" => Document::load_mem(&word(&path)?)?,
            "txt" | "md" | "markdown" => {
                let data = fs::read(&path)?;
                let enc = encoding_rs::Encoding::for_bom(&data)
                    .map(|p| p.0)
                    .unwrap_or_else(|| {
                        if std::str::from_utf8(&data).is_ok() {
                            encoding_rs::UTF_8
                        } else {
                            encoding_rs::WINDOWS_1251
                        }
                    });
                text::create(&enc.decode(&data).0, ext != "txt")
            }
            _ => bail!("Поддерживаются MD, MARKDOWN, TXT, PDF, DOC и DOCX"),
        };
        ensure!(!doc.is_encrypted(), "PDF защищён паролем");
        let mut marks = vec![];
        let mut layer = None;
        for id in doc.get_pages().into_values() {
            let (items, l) = restore(&mut doc, id);
            layer = layer.or(l);
            marks.push(items);
        }
        ensure!(!marks.is_empty(), "Нет страниц");
        let mut bytes = vec![];
        doc.prune_objects();
        doc.compress();
        doc.save_to(&mut bytes)?;
        Ok(Self {
            path,
            bytes,
            saved: marks.clone(),
            marks,
            layer,
            base: doc,
        })
    }
    pub fn pdf(&self) -> Result<Vec<u8>> {
        if self.marks.iter().all(Vec::is_empty) {
            return Ok(self.bytes.clone());
        }
        let mut doc = self.base.clone();
        if doc.version.as_str() < "1.5" {
            doc.version = "1.7".into()
        }
        let layer = match self.layer {
            Some(id) => id,
            None => add_layer(&mut doc)?,
        };
        let font = self
            .marks
            .iter()
            .flatten()
            .any(|m| m.0 == "text")
            .then(|| text::font(&mut doc));
        for (id, marks) in doc.get_pages().into_values().zip(&self.marks) {
            if !marks.is_empty() {
                overlay(&mut doc, id, marks, layer, font)?
            }
        }
        let mut bytes = vec![];
        doc.compress();
        doc.save_to(&mut bytes)?;
        Ok(bytes)
    }
    pub fn save(&mut self, path: &Path) -> Result<()> {
        if path.exists() {
            ensure!(
                path.canonicalize()? != self.path.canonicalize()?,
                "Выберите другое имя, чтобы сохранить оригинал"
            )
        }
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("Неверный путь")?)?;
        tmp.write_all(&self.pdf()?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(path)?;
        self.saved = self.marks.clone();
        Ok(())
    }
}
