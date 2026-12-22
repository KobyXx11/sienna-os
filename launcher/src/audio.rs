//! Plays Sienna's sound through the normal Windows sound output.

use std::ptr::null_mut;
use windows_sys::Win32::Media::Audio::*;

const HDR: u32 = std::mem::size_of::<WAVEHDR>() as u32;

#[derive(Default)]
pub struct Player {
    out: Option<usize>,
    bufs: Vec<Box<(WAVEHDR, Vec<u8>)>>,
    rate_bytes: usize,
    float: bool,
}

impl Player {
    pub fn open(&mut self, rate: u32, channels: u8, bits: u8, float: bool) -> bool {
        self.close();
        let block = channels as u16 * bits as u16 / 8;
        let f = WAVEFORMATEX { wFormatTag: if float { 3 } else { 1 }, nChannels: channels as u16, nSamplesPerSec: rate, nAvgBytesPerSec: rate * block as u32, nBlockAlign: block, wBitsPerSample: bits as u16, cbSize: 0 };
        let mut h: HWAVEOUT = null_mut();
        if unsafe { waveOutOpen(&mut h, WAVE_MAPPER, &f, 0, 0, CALLBACK_NULL) } == 0 {
            self.out = Some(h as usize);
            self.rate_bytes = (rate * block as u32) as usize;
            self.float = float;
        }
        self.out.is_some()
    }
    pub fn play(&mut self, d: &[u8]) {
        let Some(h) = self.out else { return };
        let h = h as HWAVEOUT;
        self.bufs.retain_mut(|b| {
            let done = b.0.dwFlags & WHDR_DONE != 0;
            if done {
                unsafe { waveOutUnprepareHeader(h, &mut b.0, HDR) };
            }
            !done
        });
        let waiting: usize = self.bufs.iter().map(|b| b.1.len()).sum();
        // Too far behind: drop a little so sound stays in step with the picture.
        if waiting > self.rate_bytes * 160 / 1000 {
            return;
        }
        // Starting up, or after a gap: a short silence absorbs uneven timing.
        if waiting == 0 {
            let n = self.rate_bytes * 40 / 1000 & !15;
            self.queue(h, vec![0; n]);
        }
        self.queue(h, d.to_vec());
    }
    fn queue(&mut self, h: HWAVEOUT, d: Vec<u8>) {
        let mut b: Box<(WAVEHDR, Vec<u8>)> = Box::new((unsafe { std::mem::zeroed() }, d));
        b.0.lpData = b.1.as_mut_ptr();
        b.0.dwBufferLength = b.1.len() as u32;
        unsafe {
            if waveOutPrepareHeader(h, &mut b.0, HDR) == 0 && waveOutWrite(h, &mut b.0, HDR) == 0 {
                self.bufs.push(b);
            }
        }
    }
    fn close(&mut self) {
        if let Some(h) = self.out.take() {
            let h = h as HWAVEOUT;
            unsafe {
                waveOutReset(h);
                for b in &mut self.bufs {
                    waveOutUnprepareHeader(h, &mut b.0, HDR);
                }
                waveOutClose(h);
            }
        }
        self.bufs.clear();
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.close();
    }
}
