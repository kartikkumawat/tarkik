use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::thread;
use std::time::Instant;
use tarkik_filesystem::RepositoryScanner;
use tempfile::tempdir;

#[test]
fn test_large_payload_and_nested_structure() {
    println!("\n========================================================");
    println!("🧪 LARGE PAYLOAD & DEEP STRUCTURE STRESS TEST (5,000 FILES)");
    println!("========================================================");

    let temp_dir = tempdir().expect("failed to create tempdir");
    let root = temp_dir.path();

    let num_dirs = 50;
    let files_per_dir = 100;
    let total_small_files = num_dirs * files_per_dir;
    let mut total_bytes_created: u64 = 0;

    println!(
        "📁 Generating {} directories with {} files each (total: {} files)...",
        num_dirs, files_per_dir, total_small_files
    );

    let gen_start = Instant::now();

    for d in 0..num_dirs {
        let depth = (d % 10) + 1;
        let mut dir_path = root.to_path_buf();
        for level in 0..depth {
            dir_path = dir_path.join(format!("level_{level}"));
        }
        dir_path = dir_path.join(format!("module_{d}"));
        fs::create_dir_all(&dir_path).expect("create dir");

        for f in 0..files_per_dir {
            let ext = match f % 4 {
                0 => "rs",
                1 => "py",
                2 => "ts",
                _ => "json",
            };
            let file_path = dir_path.join(format!("component_{f}.{ext}"));
            let content = format!(
                "// Auto-generated Tarkik test module {d} file {f}\n\
                 pub fn execute_operation_{f}(input: &str) -> Result<String, String> {{\n\
                     let payload = \"data payload block with repeated bytes for hashing test\";\n\
                     Ok(format!(\"{{input}}_{{payload}}_{d}_{f}\"))\n\
                 }}\n"
            );

            let content_bytes = content.as_bytes();
            total_bytes_created += content_bytes.len() as u64;

            let file = File::create(&file_path).expect("create file");
            let mut writer = BufWriter::new(file);
            writer.write_all(content_bytes).expect("write bytes");
        }
    }

    // Add Large Legitimate Files (5 MB and 8 MB)
    let large_file_1 = root.join("large_service.rs");
    let large_file_2 = root.join("large_dataset.json");
    let large_bytes_1 = 5 * 1024 * 1024;
    let large_bytes_2 = 8 * 1024 * 1024;
    write_zero_payload(&large_file_1, large_bytes_1);
    write_zero_payload(&large_file_2, large_bytes_2);
    total_bytes_created += (large_bytes_1 + large_bytes_2) as u64;

    // Add Oversized File (25 MB) to test DoS Gating
    let oversized_file = root.join("oversized_dump.bin");
    write_zero_payload(&oversized_file, 25 * 1024 * 1024);

    // Add Ignored Directories (.git and node_modules)
    let ignored_node_modules = root.join("node_modules").join("heavy_lib");
    let ignored_git = root.join(".git").join("objects");
    fs::create_dir_all(&ignored_node_modules).expect("create node_modules");
    fs::create_dir_all(&ignored_git).expect("create .git");

    for i in 0..100 {
        fs::write(
            ignored_node_modules.join(format!("junk_{i}.js")),
            b"module.exports = {};",
        )
        .expect("write junk");
        fs::write(
            ignored_git.join(format!("pack_{i}.pack")),
            b"git binary pack data",
        )
        .expect("write git");
    }

    let gen_duration = gen_start.elapsed();
    println!(
        "✅ Dataset generation finished in {:.2?} (Total Payload: {:.2} MB)",
        gen_duration,
        total_bytes_created as f64 / (1024.0 * 1024.0)
    );

    // RUN 1: BATCH INGESTION
    println!("\n⚡ [RUN 1: Batch Mode] Running scan_repository...");
    let scanner = RepositoryScanner::new();
    let scan_start = Instant::now();
    let discovered = scanner
        .scan_repository(root)
        .expect("scan_repository failed");
    let scan_duration = scan_start.elapsed();

    let total_files = discovered.len();
    let total_scanned_bytes: u64 = discovered.iter().map(|f| f.size_bytes).sum();
    let mb_scanned = total_scanned_bytes as f64 / (1024.0 * 1024.0);
    let seconds = scan_duration.as_secs_f64();

    println!("📊 BATCH SCANNER METRICS:");
    println!("   ⏱️  Total Latency:          {:.2?}", scan_duration);
    println!("   📁 Discovered Files:       {} files", total_files);
    println!("   📦 Processed Data:         {:.2} MB", mb_scanned);
    println!(
        "   🚀 Throughput (Files):     {:.0} files/sec",
        total_files as f64 / seconds
    );
    println!(
        "   ⚡ Throughput (Bandwidth): {:.2} MB/sec",
        mb_scanned / seconds
    );

    assert_eq!(total_files, total_small_files + 2);

    // RUN 2: STREAMING PIPELINED WORKLOAD (Bounded Queue)
    println!("\n⚡ [RUN 2: Pipelined Streaming Mode] Running scan_repository_streaming...");
    let (tx, rx) = crossbeam_channel::bounded(256);
    let scanner_clone = RepositoryScanner::new();
    let root_path = root.to_path_buf();

    let stream_start = Instant::now();
    let handle = thread::spawn(move || {
        scanner_clone
            .scan_repository_streaming(&root_path, tx)
            .expect("streaming scan")
    });

    let mut stream_count = 0;
    let mut first_file_time = None;

    for _file in rx {
        if first_file_time.is_none() {
            first_file_time = Some(stream_start.elapsed());
        }
        stream_count += 1;
    }

    let stream_total_files = handle.join().expect("join scanner thread");
    let stream_duration = stream_start.elapsed();

    println!("📊 PIPELINED STREAMING METRICS:");
    println!(
        "   ⏱️  Time to First File (TTFF): {:.2?}",
        first_file_time.unwrap_or_default()
    );
    println!("   ⏱️  Total Stream Latency:      {:.2?}", stream_duration);
    println!("   📁 Streamed Files:             {} files", stream_count);
    println!(
        "   🚀 Streaming Rate:             {:.0} files/sec",
        stream_count as f64 / stream_duration.as_secs_f64()
    );

    assert_eq!(stream_count, total_files);
    assert_eq!(stream_total_files, total_files);
    println!("\n🎉 ALL TESTS & WORKLOAD RUNS PASSED!\n");
}

fn write_zero_payload(path: &Path, size_bytes: usize) {
    let file = File::create(path).expect("create file");
    let mut writer = BufWriter::with_capacity(128 * 1024, file);
    let chunk = [0xAAu8; 64 * 1024];
    let chunks = size_bytes / chunk.len();
    for _ in 0..chunks {
        writer.write_all(&chunk).expect("write chunk");
    }
    let remainder = size_bytes % chunk.len();
    if remainder > 0 {
        writer
            .write_all(&chunk[..remainder])
            .expect("write remainder");
    }
}
