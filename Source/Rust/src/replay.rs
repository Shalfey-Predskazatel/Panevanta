//! Feed real decoded RGB24 motion to the same D3D11 detector and video engine
//! as live capture. This test runs off screen without touching a user window.
use crate::{
    engine::{EngineApi, Parameters},
    win,
};
use std::{env, fs, path::PathBuf, thread, time::Duration};
use windows::{
    core::Interface,
    Win32::{
        Foundation::RECT,
        Graphics::{Direct3D11::*, Dxgi::Common::*},
        System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess,
    },
};

#[test]
#[ignore = "needs 640x360 RGB24 24000/1001 replay clip and installed NVIDIA bridge"]
fn replay_drawings() {
    const W: usize = 640;
    const H: usize = 360;
    let path = PathBuf::from(env::var_os("PANEVANTA_TEST_RGB").unwrap());
    let log = path.with_extension("trace");
    let bytes = fs::read(&path).unwrap();
    let n = bytes.len() / (W * H * 3);
    assert!(n >= 120 && bytes.len() == n * W * H * 3);
    let api = EngineApi::load(&PathBuf::from(
        env::var_os("PANEVANTA_TEST_PROGRAM").unwrap(),
    ))
    .unwrap();
    let device = api.capture_device().unwrap();
    let dxgi: IDirect3DDxgiInterfaceAccess = device.cast().unwrap();
    let dev: ID3D11Device = unsafe { dxgi.GetInterface().unwrap() };
    let context = unsafe { dev.GetImmediateContext().unwrap() };
    let mut texture = None;
    unsafe {
        dev.CreateTexture2D(
            &D3D11_TEXTURE2D_DESC {
                Width: W as u32,
                Height: H as u32,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                ..Default::default()
            },
            None,
            Some(&mut texture),
        )
        .unwrap();
    }
    let texture = texture.unwrap();
    let overlay = win::Overlay::new(RECT {
        left: 0,
        top: 0,
        right: W as i32,
        bottom: H as i32,
    })
    .unwrap();
    let engine = api
        .open(
            &texture,
            overlay.render,
            &Parameters {
                width: W as i32,
                height: H as i32,
                fps: 60,
                factor: 9,
                quality: 0,
                sr: 0,
                hdr: 0,
                display_hdr: 0,
                peak: 0,
                white: 1.,
                scale: 1.,
            },
            false,
            &log,
        )
        .unwrap();
    let lut: Vec<u16> = (0..256)
        .map(|v| {
            let v = v as f32 / 255.;
            let linear = if v < 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            };
            if linear == 0. {
                0
            } else {
                ((linear.to_bits() - 0x38000000) >> 13) as u16
            }
        })
        .collect();
    let mut pixels = vec![[0x3c00u16; 4]; W * H];
    let start = win::qpc();
    let freq = win::frequency();
    let mut count = 0;
    let mut last = usize::MAX;
    let mut bad = 0;
    let ticks = n * 1001 / 400;
    for tick in 0..ticks {
        let idx = tick * 400 / 1001;
        if last != idx {
            let pos = idx * W * H * 3;
            for (dst, src) in pixels.iter_mut().zip(bytes[pos..].chunks_exact(3)) {
                for channel in 0..3 {
                    dst[channel] = lut[src[channel] as usize];
                }
            }
            unsafe {
                context.UpdateSubresource(
                    &texture,
                    0,
                    None,
                    pixels.as_ptr().cast(),
                    (W * 8) as u32,
                    0,
                )
            };
        }
        let time = start + tick as i64 * freq / 60;
        while win::qpc() < time {
            win::pump_messages();
            if time - win::qpc() > freq / 500 {
                thread::sleep(Duration::from_millis(1))
            } else {
                thread::yield_now();
            }
        }
        if engine.changed(&texture) {
            bad += usize::from(idx == last);
            count += 1;
            engine.submit(Some(&texture), count, time).unwrap();
        } else {
            engine.submit(None, 0, 0).unwrap();
        }
        last = idx;
    }
    for _ in 0..50 {
        win::pump_messages();
        thread::sleep(Duration::from_millis(10));
    }
    drop(engine);
    let text = fs::read_to_string(&log).unwrap();
    let frames = text
        .lines()
        .filter(|s| s.starts_with("PANE_FRAME "))
        .count();
    println!("input={n} samples={ticks} accepted={count} fps={:.2} shown={frames} accepted_identical={bad}",count as f64*60./ticks as f64);
    assert_eq!(bad, 0);
    let exact = 1 + bytes.chunks_exact(W*H*3).zip(bytes.chunks_exact(W*H*3).skip(1)).filter(|(a,b)| a!=b).count();
    assert_eq!(count as usize, exact);
    assert!(text.lines().any(|l|l.starts_with("PANE_FRAME ") && l.split_whitespace().nth(2)==Some(&count.to_string())));
    assert!(count <= n as i64 && count > 0 && frames >= count as usize);
}
