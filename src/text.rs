use epaint_default_fonts::UBUNTU_LIGHT;
use lopdf::{Document, Object, ObjectId, Stream, dictionary};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::fmt::Write;
use ttf_parser::Face;

fn face() -> &'static Face<'static> {
    static FONT: std::sync::OnceLock<Face<'static>> = std::sync::OnceLock::new();
    FONT.get_or_init(|| Face::parse(UBUNTU_LIGHT, 0).unwrap())
}
fn advance(f: &Face, c: char) -> f32 {
    f.glyph_index(c)
        .and_then(|id| f.glyph_hor_advance(id))
        .unwrap_or(600) as f32
        / f.units_per_em() as f32
}
pub fn width(s: &str, size: f32) -> f32 {
    let f = face();
    s.chars().map(|c| advance(f, c) * size).sum()
}

// Use UTF-16 code units as CIDs. An explicit ToUnicode map preserves copy/paste.
pub fn font(doc: &mut Document) -> ObjectId {
    let f = face();
    let file = doc.add_object(Stream::new(
        dictionary! {"Length1"=>UBUNTU_LIGHT.len() as i64},
        UBUNTU_LIGHT.to_vec(),
    ));
    let desc=doc.add_object(dictionary!{"Type"=>"FontDescriptor","FontName"=>"Ubuntu-Light","Flags"=>32,"FontBBox"=>vec![(-500).into(),(-400).into(),1500.into(),1200.into()],"Ascent"=>930,"Descent"=>-250,"CapHeight"=>700,"ItalicAngle"=>0,"StemV"=>80,"FontFile2"=>file});
    let mut map = vec![0u8; 131072];
    let mut widths = Vec::new();
    for i in 0..=65535u32 {
        if let Some(c) = char::from_u32(i)
            && let Some(id) = f.glyph_index(c)
        {
            map[2 * i as usize..2 * i as usize + 2].copy_from_slice(&id.0.to_be_bytes());
            widths.push(Object::Integer(i as i64));
            widths.push(Object::Array(vec![Object::Integer(
                (advance(f, c) * 1000.).round() as i64,
            )]));
        }
    }
    let gid = doc.add_object(Stream::new(dictionary! {}, map));
    let sys = dictionary! {"Registry"=>Object::string_literal("Adobe"),"Ordering"=>Object::string_literal("Identity"),"Supplement"=>0};
    let cid=doc.add_object(dictionary!{"Type"=>"Font","Subtype"=>"CIDFontType2","BaseFont"=>"Ubuntu-Light","CIDSystemInfo"=>sys,"FontDescriptor"=>desc,"CIDToGIDMap"=>gid,"W"=>widths});
    let unicode=doc.add_object(Stream::new(dictionary!{},b"/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def /CMapName /Adobe-Identity-UCS def /CMapType 2 def 1 begincodespacerange <0000> <FFFF> endcodespacerange 1 beginbfrange <0000> <FFFF> <0000> endbfrange endcmap CMapName currentdict /CMap defineresource pop end end".to_vec()));
    doc.add_object(dictionary!{"Type"=>"Font","Subtype"=>"Type0","BaseFont"=>"Ubuntu-Light","Encoding"=>"Identity-H","DescendantFonts"=>vec![cid.into()],"ToUnicode"=>unicode})
}
pub fn hex(s: &str) -> String {
    let mut out = String::new();
    for n in s.encode_utf16() {
        write!(out, "{n:04X}").unwrap()
    }
    out
}

struct Layout {
    pages: Vec<String>,
    x: f32,
    y: f32,
    size: f32,
    bold: bool,
    italic: bool,
    code: bool,
}
impl Layout {
    fn newline(&mut self) {
        self.y += self.size * 1.48;
        self.x = 48.;
    }
    fn write(&mut self, s: &str) {
        let f = face();
        for word in s.split_inclusive(char::is_whitespace) {
            let len = word.chars().map(|c| advance(f, c) * self.size).sum::<f32>();
            if self.x > 48. && self.x + len > 547. {
                self.newline()
            }
            let mut part = String::new();
            for c in word.chars() {
                if c == '\n' {
                    self.flush(&part);
                    part.clear();
                    self.newline();
                    continue;
                }
                if c == '\r' {
                    continue;
                }
                if self.x + advance(f, c) * self.size > 547. && !part.is_empty() {
                    self.flush(&part);
                    part.clear();
                    self.newline();
                }
                part.push(c);
                self.x += advance(f, c) * self.size;
            }
            self.flush(&part);
        }
    }
    fn flush(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        if self.y + self.size > 795. {
            self.pages.push(String::new());
            self.y = 48.;
        }
        let x = self.x - width(s, self.size);
        let y = 842. - self.y - self.size;
        let color = if self.code {
            "0.04 0.39 0.35"
        } else {
            "0.09 0.11 0.14"
        };
        let skew = if self.italic { 0.2 } else { 0. };
        let mode = if self.bold { "0.4 w 2 Tr" } else { "0 Tr" };
        writeln!(
            self.pages.last_mut().unwrap(),
            "q {color} rg {color} RG BT /F {} Tf {mode} 1 0 {skew} 1 {x} {y} Tm <{}> Tj ET Q",
            self.size,
            hex(s)
        )
        .unwrap();
    }
}
pub fn create(input: &str, md: bool) -> Document {
    let mut l = Layout {
        pages: vec![String::new()],
        x: 48.,
        y: 48.,
        size: 12.,
        bold: false,
        italic: false,
        code: false,
    };
    let input = input.replace('\t', "    ");
    if !md {
        l.write(&input)
    } else {
        for event in Parser::new_ext(&input, Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS) {
            match event {
                Event::Start(Tag::Heading { level, .. }) => {
                    l.size = match level as u8 {
                        1 => 25.,
                        2 => 20.,
                        _ => 16.,
                    };
                    l.bold = true
                }
                Event::End(TagEnd::Heading(_)) => {
                    l.newline();
                    l.size = 12.;
                    l.bold = false
                }
                Event::Start(Tag::Strong) => l.bold = true,
                Event::End(TagEnd::Strong) => l.bold = false,
                Event::Start(Tag::Emphasis) => l.italic = true,
                Event::End(TagEnd::Emphasis) => l.italic = false,
                Event::Start(Tag::CodeBlock(_)) => l.code = true,
                Event::End(TagEnd::CodeBlock) => {
                    l.code = false;
                    l.newline()
                }
                Event::Start(Tag::Item) => l.write("•  "),
                Event::End(TagEnd::Paragraph) => {
                    l.newline();
                    l.y += 6.
                }
                Event::End(TagEnd::Item | TagEnd::TableRow | TagEnd::TableHead)
                | Event::HardBreak => l.newline(),
                Event::End(TagEnd::TableCell) => l.write("    "),
                Event::Text(s) => l.write(&s),
                Event::Code(s) => {
                    l.code = true;
                    l.write(&s);
                    l.code = false
                }
                Event::SoftBreak => l.write(" "),
                Event::TaskListMarker(done) => l.write(if done { "[x] " } else { "[ ] " }),
                Event::Rule => {
                    l.write("————————");
                    l.newline()
                }
                _ => {}
            }
        }
    }
    let mut d = Document::with_version("1.7");
    let pages = d.new_object_id();
    let font = font(&mut d);
    let mut ids = Vec::new();
    for content in l.pages {
        let stream = d.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let id=d.add_object(dictionary!{"Type"=>"Page","Parent"=>pages,"Contents"=>stream,"MediaBox"=>vec![0.into(),0.into(),595.into(),842.into()],"Resources"=>dictionary!{"Font"=>dictionary!{"F"=>font}}});
        ids.push(Object::Reference(id));
    }
    d.objects.insert(
        pages,
        dictionary! {"Type"=>"Pages","Count"=>ids.len() as i64,"Kids"=>ids}.into(),
    );
    let root = d.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
    d.trailer.set("Root", root);
    d
}
