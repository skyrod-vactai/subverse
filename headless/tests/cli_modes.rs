use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn temp_test_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("subverse_cli_{tag}_{}_{}", std::process::id(), ns));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn subverse_bin() -> &'static str {
    env!("CARGO_BIN_EXE_subverse")
}

#[test]
fn one_shot_program_and_exit_codes() {
    let dir = temp_test_dir("oneshot");

    let ok_out = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .args(["-p", "1 2 +"])
        .output()
        .expect("run subverse -p");
    assert!(
        ok_out.status.success(),
        "expected exit 0, stderr: {}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&ok_out.stdout).trim(), "3");

    let err_out = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .args(["-p", "\"missing_weave_xyz\" weave-pipe"])
        .output()
        .expect("run subverse error case");
    assert!(
        !err_out.status.success(),
        "expected non-zero exit code on Subverse error"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn file_stdin_and_persistent_identity() {
    let dir = temp_test_dir("identity");
    let script = dir.join("get_id.kcats");
    std::fs::write(&script, "identity graph-query first [i address] 🔍\n").unwrap();

    let out1 = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .arg("-f")
        .arg(&script)
        .output()
        .expect("run subverse -f");
    assert!(
        out1.status.success(),
        "file mode failed: {}",
        String::from_utf8_lossy(&out1.stderr)
    );
    let addr1 = String::from_utf8_lossy(&out1.stdout).trim().to_string();
    assert!(addr1.len() > 10, "expected valid root address string, got {addr1:?}");

    let mut child = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stdin subverse");
    child
        .stdin
        .take()
        .unwrap()
        .write_all("identity graph-query first [i address] 🔍\n".as_bytes())
        .unwrap();
    let out2 = child.wait_with_output().unwrap();
    assert!(
        out2.status.success(),
        "stdin mode failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let addr2 = String::from_utf8_lossy(&out2.stdout).trim().to_string();
    assert_eq!(addr1, addr2, "identity must persist across invocations on same --data-dir");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn lockfile_blocks_concurrent_process_on_same_data_dir() {
    let dir = temp_test_dir("lock");
    let mut daemon = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .arg("--daemon")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn daemon");

    let deadline = Instant::now() + Duration::from_secs(15);
    while (!dir.join("keystore.json").exists() || !dir.join("subverse.lock").exists())
        && Instant::now() < deadline
    {
        if let Some(st) = daemon.try_wait().unwrap() {
            panic!("daemon exited unexpectedly early with {st}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(dir.join("subverse.lock").exists(), "daemon did not create subverse.lock");

    let second = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .args(["-p", "1 2 +"])
        .output()
        .expect("run second process");
    assert!(
        !second.status.success(),
        "concurrent subverse on locked --data-dir must fail fast"
    );
    let stderr = String::from_utf8_lossy(&second.stderr);
    assert!(
        stderr.contains("subverse.lock"),
        "expected lockfile message on stderr, got: {stderr}"
    );

    let _ = daemon.kill();
    let _ = daemon.wait();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn interactive_length_prefixed_mode() {
    let dir = temp_test_dir("interactive");
    let mut child = Command::new(subverse_bin())
        .args(["--no-mdns", "--no-default-relay", "--data-dir"])
        .arg(&dir)
        .arg("-i")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn -i");

    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let mut read_frame = || -> String {
        let mut len_line = String::new();
        stdout.read_line(&mut len_line).expect("read reply length");
        let len: usize = len_line
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("invalid reply length {len_line:?}: {e}"));
        let mut buf = vec![0u8; len];
        stdout.read_exact(&mut buf).expect("read reply bytes");
        // consume trailing newline from println!
        let mut nl = [0u8; 1];
        let _ = stdout.read_exact(&mut nl);
        String::from_utf8(buf).unwrap().trim().to_string()
    };

    stdin.write_all(b"5\n1 2 +").unwrap();
    stdin.flush().unwrap();
    assert_eq!(read_frame(), "3");

    stdin.write_all(b"4\n10 *").unwrap();
    stdin.flush().unwrap();
    assert_eq!(read_frame(), "30");

    drop(stdin);
    let status = child.wait().unwrap();
    assert!(status.success(), "-i mode should exit 0 cleanly on EOF");

    let _ = std::fs::remove_dir_all(&dir);
}
