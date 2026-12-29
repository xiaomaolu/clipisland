use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use windows::Graphics::Imaging::BitmapDecoder;
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub use crate::platform_win::messages::WM_OCR_READY;

struct OcrJob {
    item_id: String,
    png_bytes: Vec<u8>,
}

pub struct OcrResult {
    pub item_id: String,
    pub text: String,
}

/// Pure native Windows 10/11 offline OCR worker (`Windows.Media.Ocr`).
/// Zero external models, zero network calls, runs asynchronously off the UI thread.
pub struct OcrWorker {
    tx: Sender<OcrJob>,
    rx: Receiver<OcrResult>,
}

impl OcrWorker {
    pub fn start(hwnd: HWND) -> std::io::Result<Self> {
        let (tx, jobs) = mpsc::channel::<OcrJob>();
        let (res_tx, rx) = mpsc::channel::<OcrResult>();
        let target = hwnd.0 as isize;

        thread::Builder::new()
            .name("clipisland-ocr".into())
            .spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                let hwnd = HWND(target as *mut _);
                let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok();

                while let Ok(job) = jobs.recv() {
                    let Some(ref ocr) = engine else {
                        continue;
                    };
                    if let Some(text) = recognize_png(ocr, &job.png_bytes) {
                        if !text.trim().is_empty() {
                            if res_tx
                                .send(OcrResult {
                                    item_id: job.item_id,
                                    text,
                                })
                                .is_err()
                            {
                                break;
                            }
                            unsafe {
                                if PostMessageW(hwnd, WM_OCR_READY, WPARAM(0), LPARAM(0)).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }

                unsafe {
                    CoUninitialize();
                }
            })?;

        Ok(Self { tx, rx })
    }

    pub fn enqueue(&self, item_id: String, png_bytes: Vec<u8>) {
        if png_bytes.is_empty() || png_bytes.len() > 24 * 1024 * 1024 {
            return;
        }
        let _ = self.tx.send(OcrJob { item_id, png_bytes });
    }

    pub fn try_recv(&self) -> Option<OcrResult> {
        self.rx.try_recv().ok()
    }
}

fn recognize_png(engine: &OcrEngine, png_bytes: &[u8]) -> Option<String> {
    let writer = DataWriter::new().ok()?;
    writer.WriteBytes(png_bytes).ok()?;
    let buffer = writer.DetachBuffer().ok()?;

    let stream = InMemoryRandomAccessStream::new().ok()?;
    let _ = stream.WriteAsync(&buffer).ok()?.get().ok()?;
    stream.Seek(0).ok()?;

    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.get().ok()?;
    let bitmap = decoder.GetSoftwareBitmapAsync().ok()?.get().ok()?;
    let result = engine.RecognizeAsync(&bitmap).ok()?.get().ok()?;
    let text = result.Text().ok()?.to_string();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
