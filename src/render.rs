//! Minimal bindings to PDFium's public C API. All handles stay on the UI thread.
use anyhow::{Context, Result, ensure};
use eframe::egui::{ColorImage, Rect, pos2};
use libloading::Library;
use std::{ffi::c_void, path::PathBuf, ptr::null_mut};
type Handle = *mut c_void;

macro_rules! bindings {
    ($($name:ident ($($arg:ty),*) $(-> $ret:ty)?; )*) => {
        #[allow(non_snake_case)]
        pub struct Engine { _lib: Library, $($name:unsafe extern "system" fn($($arg),*) $(-> $ret)?,)* }
        impl Engine {
            pub fn new() -> Result<Self> {
                let name = if cfg!(windows) {"pdfium.dll"} else {"libpdfium.so"};
                let mut path = std::env::current_exe()?.with_file_name(name);
                if !path.exists() && cfg!(debug_assertions) {
                    path=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime").join(name);
                }
                // SAFETY: symbols and signatures correspond to fpdfview.h and fpdf_text.h.
                unsafe {
                    let lib = Library::new(&path).with_context(||format!("Не удалось загрузить {}",path.display()))?;
                    let api = Self { $($name:*lib.get(concat!(stringify!($name),"\0").as_bytes())?,)* _lib:lib };
                    (api.FPDF_InitLibrary)();
                    Ok(api)
                }
            }
        }
    };
}
bindings! {
    FPDF_InitLibrary();
    FPDF_DestroyLibrary();
    FPDF_LoadMemDocument64(*const u8,usize,Handle)->Handle;
    FPDF_CloseDocument(Handle);
    FPDF_LoadPage(Handle,i32)->Handle;
    FPDF_ClosePage(Handle);
    FPDF_GetPageWidthF(Handle)->f32;
    FPDF_GetPageHeightF(Handle)->f32;
    FPDF_PageToDevice(Handle,i32,i32,i32,i32,i32,f64,f64,*mut i32,*mut i32)->i32;
    FPDFBitmap_CreateEx(i32,i32,i32,*mut u8,i32)->Handle;
    FPDFBitmap_Destroy(Handle);
    FPDF_RenderPageBitmap(Handle,Handle,i32,i32,i32,i32,i32,i32);
    FPDFText_LoadPage(Handle)->Handle;
    FPDFText_CountChars(Handle)->i32;
    FPDFText_GetUnicode(Handle,i32)->u32;
    FPDFText_GetCharBox(Handle,i32,*mut f64,*mut f64,*mut f64,*mut f64)->i32;
    FPDFText_ClosePage(Handle);
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { (self.FPDF_DestroyLibrary)() }
    }
}

#[derive(Clone)]
pub struct Glyph {
    pub ch: char,
    pub rect: Rect,
}
pub struct Page {
    pub width: f32,
    pub height: f32,
    pub chars: Vec<Glyph>,
    pub image: ColorImage,
}

impl Engine {
    pub fn render(&self, bytes: &[u8], index: usize, scale: f32, dark: bool) -> Result<Page> {
        // SAFETY: 'bytes' and bitmap storage outlive the corresponding PDFium handles.
        unsafe {
            let doc = (self.FPDF_LoadMemDocument64)(bytes.as_ptr(), bytes.len(), null_mut());
            ensure!(!doc.is_null(), "Не удалось прочитать PDF");
            let page = (self.FPDF_LoadPage)(doc, index as i32);
            if page.is_null() {
                (self.FPDF_CloseDocument)(doc);
                anyhow::bail!("Страница недоступна")
            }
            let result = self.read_page(page, scale, dark);
            (self.FPDF_ClosePage)(page);
            (self.FPDF_CloseDocument)(doc);
            result
        }
    }
    unsafe fn read_page(&self, p: Handle, scale: f32, dark: bool) -> Result<Page> {
        unsafe {
            let width = (self.FPDF_GetPageWidthF)(p);
            let height = (self.FPDF_GetPageHeightF)(p);
            ensure!(
                width > 0. && height > 0. && width.max(height) < 1e7,
                "Недопустимый размер страницы"
            );
            let factor = scale.min(4600. / width.max(height));
            let w = (width * factor).ceil().max(1.) as i32;
            let h = (height * factor).ceil().max(1.) as i32;
            let mut pixels = vec![255u8; (w * h * 4) as usize];
            let bmp = (self.FPDFBitmap_CreateEx)(w, h, 4, pixels.as_mut_ptr(), 4 * w);
            ensure!(!bmp.is_null(), "Недостаточно памяти");
            (self.FPDF_RenderPageBitmap)(bmp, p, 0, 0, w, h, 0, 1);
            (self.FPDFBitmap_Destroy)(bmp);
            for px in pixels.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                if dark {
                    let v = px[0].min(px[1]).min(px[2]);
                    let hi = px[0].max(px[1]).max(px[2]);
                    // Reverse lightness continuously, retaining hue at antialiased edges.
                    let y = (255 - hi) as u16 * 207 / 255;
                    for (channel, floor) in px[..3].iter_mut().zip([26u16, 31, 39]) {
                        let chroma = (*channel - v) as u16;
                        *channel = (floor + y + chroma).min(255) as u8;
                    }
                }
                px[3] = 255;
            }
            let mut chars = Vec::new();
            let text = (self.FPDFText_LoadPage)(p);
            if !text.is_null() {
                let pos = |x, y| {
                    let (mut a, mut b) = (0, 0);
                    (self.FPDF_PageToDevice)(p, 0, 0, 100000, 100000, 0, x, y, &mut a, &mut b);
                    pos2(a as f32 * width / 100000., b as f32 * height / 100000.)
                };
                for i in 0..(self.FPDFText_CountChars)(text) {
                    let Some(ch) = char::from_u32((self.FPDFText_GetUnicode)(text, i)) else {
                        continue;
                    };
                    if ch == '\r' || ch == '\0' {
                        continue;
                    }
                    let (mut l, mut r, mut b, mut t) = (0., 0., 0., 0.);
                    let rect = if ch != '\n'
                        && (self.FPDFText_GetCharBox)(text, i, &mut l, &mut r, &mut b, &mut t) != 0
                    {
                        Rect::from_two_pos(pos(l, t), pos(r, b))
                    } else {
                        Rect::NOTHING
                    };
                    chars.push(Glyph { ch, rect });
                }
                (self.FPDFText_ClosePage)(text);
            }
            Ok(Page {
                width,
                height,
                chars,
                image: ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels),
            })
        }
    }
}
