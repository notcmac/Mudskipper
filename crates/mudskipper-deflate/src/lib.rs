//! libdeflate's whole-buffer zlib decompression (libdeflate 1.27, MIT), built from its
//! source folder by `build.rs`, behind a small safe type: one decompressor per thread. Ported 2026-12-13
//! from vodka's `larp-deflate` (GPL-3.0-or-later), which `mudskipper-hle`'s DirectStorage
//! uses first under `MUD_LIBDEFLATE`, with zlib-rs as its fallback.

#[cfg(libdeflate)]
use std::ffi::c_void;

#[cfg(libdeflate)]
unsafe extern "C" {
    fn libdeflate_alloc_decompressor() -> *mut c_void;
    fn libdeflate_free_decompressor(d: *mut c_void);
    fn libdeflate_zlib_decompress_ex(
        d: *mut c_void,
        input: *const c_void,
        in_nbytes: usize,
        out: *mut c_void,
        out_nbytes_avail: usize,
        actual_in_nbytes_ret: *mut usize,
        actual_out_nbytes_ret: *mut usize,
    ) -> i32;
}

/// Whether libdeflate was built in (its sources were found at build time).
pub const BUILT: bool = cfg!(libdeflate);

/// What a decompression ended with (`enum libdeflate_result`): 1 bad data, 2 short output (not given
/// when the actual size is asked for), 3 insufficient space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub i32);

/// A decompressor (a few KB of tables); not shared between threads.
pub struct Decompressor(#[cfg(libdeflate)] *mut c_void);

impl Decompressor {
    /// A decompressor; `None` when out of memory or without libdeflate built in ([`BUILT`]).
    pub fn new() -> Option<Decompressor> {
        #[cfg(libdeflate)]
        {
            // SAFETY: a plain call; null when out of memory.
            let d = unsafe { libdeflate_alloc_decompressor() };
            (!d.is_null()).then_some(Decompressor(d))
        }
        #[cfg(not(libdeflate))]
        None
    }

    /// Decompresses the zlib stream at the start of `input` into `out`: the bytes of `input` the stream
    /// took and the bytes written (the stream may be shorter than `out`; bytes after the stream in
    /// `input` are left alone). Its Adler-32 is checked.
    pub fn zlib(&mut self, input: &[u8], out: &mut [u8]) -> Result<(usize, usize), Error> {
        #[cfg(libdeflate)]
        {
            let (mut used, mut written) = (0usize, 0usize);
            // SAFETY: a live decompressor; the input and output hold what is passed.
            let r = unsafe {
                libdeflate_zlib_decompress_ex(
                    self.0,
                    input.as_ptr().cast(),
                    input.len(),
                    out.as_mut_ptr().cast(),
                    out.len(),
                    &mut used,
                    &mut written,
                )
            };
            if r == 0 { Ok((used, written)) } else { Err(Error(r)) }
        }
        #[cfg(not(libdeflate))]
        {
            let _ = (input, out);
            Err(Error(1))
        }
    }
}

#[cfg(libdeflate)]
impl Drop for Decompressor {
    fn drop(&mut self) {
        // SAFETY: the decompressor this owns.
        unsafe { libdeflate_free_decompressor(self.0) };
    }
}

#[cfg(all(test, libdeflate))]
mod tests {
    use super::*;

    /// `zlib.compress(b"hello hello hello hello")`, then three bytes that are not the stream's (vodka's test).
    const HELLO: [u8; 19] = [
        0x78, 0x9c, 0xcb, 0x48, 0xcd, 0xc9, 0xc9, 0x57, 0xc8, 0x40, 0x27, 0x01, 0x68, 0x03, 0x08, 0xb1, 0x00, 0x00, 0x00,
    ];

    #[test]
    fn zlib_stream_and_its_errors() {
        let text = b"hello hello hello hello";
        let stream = &HELLO[..16];
        let mut d = Decompressor::new().unwrap();
        let mut out = [0xaau8; 32];
        assert_eq!(d.zlib(stream, &mut out), Ok((16, text.len())));
        assert_eq!(&out[..text.len()], text);
        // Trailing input is left alone (and not counted as used). With an exact fit, the end of the
        // output slice is not written past.
        out.fill(0xaa);
        assert_eq!(d.zlib(&HELLO, &mut out[..text.len()]), Ok((16, text.len())));
        assert_eq!(&out[..text.len()], text);
        assert!(out[text.len()..].iter().all(|&b| b == 0xaa));

        // Insufficient space, then bad data: cut short, a wrong checksum, no stream.
        assert_eq!(d.zlib(stream, &mut out[..text.len() - 1]), Err(Error(3)));
        assert_eq!(d.zlib(stream, &mut []), Err(Error(3)));
        assert_eq!(d.zlib(&stream[..15], &mut out), Err(Error(1)));
        assert_eq!(d.zlib(&stream[..5], &mut out), Err(Error(1)));
        let mut wrong = HELLO;
        wrong[15] ^= 1;
        assert_eq!(d.zlib(&wrong, &mut out), Err(Error(1)));
        assert_eq!(d.zlib(&[], &mut out), Err(Error(1)));
        assert_eq!(d.zlib(&[0; 16], &mut out), Err(Error(1)));
        // The decompressor is good for the next stream after an error.
        out.fill(0xaa);
        assert_eq!(d.zlib(stream, &mut out), Ok((16, text.len())));
        assert_eq!(&out[..text.len()], text);
    }

    /// Data of every kind (runs, text-like, noise that does not compress, empty) at every zlib-rs level
    /// (0: stored blocks; 1: the fast path's; 9: the slowest): libdeflate gives zlib-rs's bytes exactly.
    #[test]
    fn libdeflate_gives_zlib_rs_bytes() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as u8
        };
        let samples: Vec<Vec<u8>> = vec![
            Vec::new(),
            vec![0; 1],
            vec![0x5a; 300_000],
            (0..200_000).map(|i| (i * 7 + i / 251) as u8).collect(),
            b"the quick brown fox jumps over the lazy dog; ".iter().copied().cycle().take(123_457).collect(),
            (0..70_000).map(|_| noise()).collect(),
            (0..90_000).map(|i| if i % 1000 < 600 { noise() & 3 } else { (i % 13) as u8 }).collect(),
        ];
        let mut d = Decompressor::new().unwrap();
        for (n, plain) in samples.iter().enumerate() {
            for level in [0, 1, 6, 9] {
                let mut buf = vec![0u8; zlib_rs::compress_bound(plain.len())];
                let (packed, rc) = zlib_rs::compress_slice(&mut buf, plain, zlib_rs::DeflateConfig::new(level));
                assert_eq!(rc, zlib_rs::ReturnCode::Ok);
                // (A byte more: zlib-rs cannot tell an empty stream from a full buffer at no room.)
                let mut by_zlib_rs = vec![0u8; plain.len() + 1];
                let (out, rc) = zlib_rs::decompress_slice(&mut by_zlib_rs, packed, zlib_rs::InflateConfig::default());
                assert_eq!(rc, zlib_rs::ReturnCode::Ok);
                let out = out.to_vec();
                let mut by_libdeflate = vec![0xeeu8; plain.len() + 16];
                assert_eq!(d.zlib(packed, &mut by_libdeflate), Ok((packed.len(), plain.len())), "sample {n} level {level}");
                assert_eq!(by_libdeflate[..plain.len()], out[..], "sample {n} level {level}");
                assert_eq!(out, *plain, "sample {n} level {level}");
            }
        }
    }
}
