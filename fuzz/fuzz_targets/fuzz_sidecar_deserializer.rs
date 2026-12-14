#![no_main]

use std::fs;

use libfuzzer_sys::fuzz_target;
use tarkik_analyzer::{decode_clones_cache, load_clones_cache};
use tarkik_graph::SoaCsrGraph;
use tempfile::tempdir;

#[repr(align(16))]
#[derive(Clone, Copy)]
struct Align16([u8; 16]);

fuzz_target!(|data: &[u8]| {
    // 1. Direct sidecar decode (must reject corrupt/oversized headers without OOM or panic)
    let _ = decode_clones_cache(data);

    // 2. Direct unaligned + 16-byte aligned POD CSR slab decode
    let _ = SoaCsrGraph::from_pod_slab(data);
    if !data.is_empty() && data.len() <= 256 * 1024 {
        let blocks = data.len().div_ceil(16);
        let mut aligned = vec![Align16([0u8; 16]); blocks];
        // SAFETY: `Align16` is a `#[repr(align(16))]` wrapper around `[u8; 16]` with no
        // padding or invariants, so viewing the `blocks`-element slice as `blocks * 16`
        // initialized `u8` bytes is valid and properly aligned.
        let aligned_bytes: &mut [u8] = unsafe {
            std::slice::from_raw_parts_mut(aligned.as_mut_ptr().cast::<u8>(), blocks * 16)
        };
        aligned_bytes[..data.len()].copy_from_slice(data);
        let _ = SoaCsrGraph::from_pod_slab(aligned_bytes);
    }

    // 3. Disk-backed load_clones_cache path for moderately sized payloads
    if data.len() <= 64 * 1024 {
        if let Ok(dir) = tempdir() {
            let tarkik_dir = dir.path().join(".tarkik");
            if fs::create_dir_all(&tarkik_dir).is_ok()
                && fs::write(tarkik_dir.join("clones.cache.bin"), data).is_ok()
            {
                let _ = load_clones_cache(&tarkik_dir);
            }
        }
    }
});
