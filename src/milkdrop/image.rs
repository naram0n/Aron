//! Image decoding through Windows Imaging Component.

use crate::milkdrop::preset::Image;
use std::path::Path;
use windows::Win32::Foundation::{GENERIC_READ};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{HSTRING, Result};

/// The calling thread must have COM initialised.
pub fn decode(path: &Path) -> Result<Image> {
    unsafe {
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let dec = wic.CreateDecoderFromFilename(
            &HSTRING::from(path),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let (mut w, mut h) = (0, 0);
        let frame = dec.GetFrame(0)?;
        frame.GetSize(&mut w, &mut h)?;
        // Stay within what every Direct3D 9 GPU accepts.
        let k = (4096.0 / w.max(h) as f64).min(1.0);
        (w, h) = (((w as f64 * k) as u32).max(1), ((h as f64 * k) as u32).max(1));
        let scaled = wic.CreateBitmapScaler()?;
        scaled.Initialize(&frame, w, h, WICBitmapInterpolationModeFant)?;
        let conv = wic.CreateFormatConverter()?;
        conv.Initialize(
            &scaled,
            &GUID_WICPixelFormat32bppBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let mut bytes = vec![0u8; (w * h * 4) as usize];
        conv.CopyPixels(std::ptr::null(), w * 4, &mut bytes)?;
        let bgra = bytes.chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        Ok(Image { w, h, bgra })
    }
}
