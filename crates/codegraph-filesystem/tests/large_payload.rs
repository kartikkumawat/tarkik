use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;
use std::time::Instant;
use tempfile::tempdir;
use codegraph_filesystem::RepositoryScanner;

#[test]
fn test_large_payload_and_nested_structure() {
    println!("\n========================================================");
    println!("🧪 STARTING LARGE PAYLOAD & DEEP STRUCTURE STRESS TEST");
    println!("========================================================");

    let temp_dir = tempdir().expect("failed to create tempdir");
    let root = temp_dir.path();

    // 1. Generate Deeply Nested & Wide File Structure
    let num_dirs = 50;
    let files_per_dir = 100;
    let total_small_files = num_dirs * files_per_dir; // 5,000 files
    let mut total_bytes_created: u64 = 0;

    println!("📁 Generating {} directories with {} files each (total: {} files)...", 
             num_dirs, files_per_dir, total_small_files);

    let gen_start = Instant::now();

    for d in 0..num_dirs {
        // Create nested paths up to 10 levels deep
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
                "// Auto-generated CodeGraph test module {d} file {f}\n\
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

    // 2. Add Large Legitimate Files (5 MB and 8 MB)
    let large_file_1 = root.join("large_service.rs");
    let large_file_2 = root.join("large_dataset.json");
    let large_bytes_1 = 5 * 1024 * 1024; // 5 MB
    let large_bytes_2 = 8 * 1024 * 1024; // 8 MB

    println!("📄 Generating legitimate large files (5 MB and 8 MB)...");
    write_zero_payload(&large_file_1, large_bytes_1);
    write_zero_payload(&large_file_2, large_bytes_2);
    total_bytes_created += (large_bytes_1 + large_bytes_2) as u64;

    // 3. Add Oversized File (>20MB) to test DoS Gating
    let oversized_file = root.join("oversized_dump.bin");
    let oversized_bytes = 25 * 1024 * 1024; // 25 MB (exceeds default 20MB limit)
    println!("🛡️  Generating oversized file (25 MB) to test DoS size guard...");
    write_zero_payload(&oversized_file, oversized_bytes);

    // 4. Add Ignored Directories (.git and node_modules)
    let ignored_node_modules = root.join("node_modules").join("heavy_lib");
    let ignored_git = root.join(".git").join("objects");
    fs::create_dir_all(&ignored_node_modules).expect("create node_modules");
    fs::create_dir_all(&ignored_git).expect("create .git");

    for i in 0..100 {
        fs::write(
            ignored_node_modules.join(format!("junk_{i}.js")),
            b"module.exports = {};",
        ).expect("write junk");
        fs::write(
            ignored_git.join(format!("pack_{i}.pack")),
            b"git binary pack data",
        ).expect("write git");
    }

    let gen_duration = gen_start.elapsed();
    println!("✅ Dataset generation finished in {:.2?} (Total Payload: {:.2} MB)",
             gen_duration, total_bytes_created as f64 / (1024.0 * 1024.0));

    // 5. RUN ENGINE SCANNER & HASHER
    println!("\n⚡ Running CodeGraph RepositoryScanner against large payload...");
    let scanner = RepositoryScanner::new(); // uses default 20MB limit and exclusions

    let scan_start = Instant::now();
    let discovered = scanner.scan_repository(root).expect("scan_repository failed");
    let scan_duration = scan_start.elapsed();

    // 6. VERIFY RESULTS & INVARIANTS
    let total_files = discovered.len();
    let total_scanned_bytes: u64 = discovered.iter().map(|f| f.size_bytes).sum();
    let mb_scanned = total_scanned_bytes as f64 / (1024.0 * 1024.0);
    let seconds = scan_duration.as_secs_f64();
    let files_per_sec = total_files as f64 / seconds;
    let mb_per_sec = mb_scanned / seconds;

    println!("\n📊 PERFORMANCE & THROUGHPUT BENCHMARK RESULTS:");
    println!("--------------------------------------------------------");
    println!("⏱️  Total Scanning & Hashing Time: {:.2?}", scan_duration);
    println!("📁 Discovered & Hashed Files:      {} files", total_files);
    println!("📦 Total Processed Data:           {:.2} MB", mb_scanned);
    println!("🚀 File Discovery & Hash Speed:    {:.0} files/sec", files_per_sec);
    println!("⚡ Hashing Throughput:              {:.2} MB/sec", mb_per_sec);
    println!("--------------------------------------------------------");

    // 7. ASSERTIONS & VERIFICATION OF EXPECTED RESULTS
    // Expected files = 5000 small + 2 large files = 5002 files.
    // The 25MB file must be ignored (>20MB limit).
    // The 100 node_modules files and 100 .git files must be ignored.
    assert_eq!(
        total_files,
        total_small_files + 2,
        "Scanner must discover exactly 5,002 legitimate files (excluding oversized & ignored files)"
    );

    // Verify oversized file was omitted
    let found_oversized = discovered.iter().any(|f| f.relative_path.contains("oversized_dump.bin"));
    assert!(!found_oversized, "Security check failed: oversized 25MB file was NOT filtered out!");

    // Verify ignored directories were omitted
    let found_node_modules = discovered.iter().any(|f| f.relative_path.contains("node_modules"));
    let found_git = discovered.iter().any(|f| f.relative_path.contains(".git"));
    assert!(!found_node_modules, "Exclusion check failed: node_modules files were included!");
    assert!(!found_git, "Exclusion check failed: .git files were included!");

    // Verify all revision hashes are non-empty and 64-char BLAKE3 hex strings
    for file in &discovered {
        assert_eq!(file.revision.as_str().len(), 64, "Revision hash must be 64-character hex");
    }

    println!("🎉 ALL ASSERTIONS PASSED! System performed flawlessly under large payload.\n");
}

fn write_zero_payload(path: &Path, size_bytes: usize) {
    let file = File::create(path).expect("create file");
    let mut writer = BufWriter::with_capacity(128 * 1024, file);
    let chunk = [0xAAu8; 64 * 1024]; // 64 KB pattern chunk
    let chunks = size_bytes / chunk.len();
    for _ in 0..chunks {
        writer.write_all(&chunk).expect("write chunk");
    }
    let remainder = size_bytes % chunk.len();
    if remainder > 0 {
        writer.write_all(&chunk[..remainder]).expect("write remainder");
    }
}

