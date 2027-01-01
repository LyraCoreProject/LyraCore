use super::*;
use std::{fs, process, thread};

const SECOND: Duration = Duration::from_millis(2);

// The supervisor runs its own executable again, so each child reaches the same test.
async fn supervisor(second: Duration, host: fn()) -> Command {
    if env::var_os(CHILD).is_some() {
        let _ = writeln!(stderr(), "Host started");
        host();
        process::exit(42);
    }
    if env::var_os("LYRACORE_TEST_SUPERVISOR").is_some() {
        supervise(second).await.unwrap();
        process::exit(0);
    }
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args(["--exact", thread::current().name().unwrap(), "--nocapture"])
        .env("LYRACORE_TEST_SUPERVISOR", "1")
        .env_remove("NOTIFY_SOCKET")
        .env_remove("LYRACORE_RESTART")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn stopped(command: &mut Command, code: i32) -> String {
    let output = timeout(Duration::from_secs(5), command.output())
        .await
        .expect("the supervisor kept starting the Host")
        .unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(code), "{log}");
    log
}

#[tokio::test]
async fn eight_crashes_stop_the_realm() {
    let log = stopped(&mut supervisor(SECOND, || {}).await, 78).await;
    assert_eq!(log.matches("Host started").count(), 8, "{log}");
    let waits: Vec<_> = log
        .lines()
        .filter_map(|line| line.split_once("restart in "))
        .map(|(_, wait)| wait.split('s').next().unwrap())
        .collect();
    assert_eq!(waits, ["1", "2", "4", "8", "16", "32", "60"]);
    let last = log.rsplit_once("Host started").unwrap().1;
    assert!(
        last.contains("8 crashes") && last.contains("exit status: 42"),
        "{last}"
    );
    assert!(last.contains("crash 1 of 8") && last.contains("spacetime.log.1"));
    assert!(last.contains("lyracore start") && last.contains("systemctl --user start lyracore"));
}

#[tokio::test]
async fn a_long_run_resets_the_count_and_the_wait() {
    let mut command = supervisor(SECOND, || {
        let mut starts = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("starts")
            .unwrap();
        starts.write_all(b"x").unwrap();
        if starts.metadata().unwrap().len() == 2 {
            thread::sleep(SECOND * 301);
        }
    })
    .await;
    let dir = tempfile::tempdir().unwrap();
    let log = stopped(command.current_dir(dir.path()), 78).await;
    assert_eq!(log.matches("Host started").count(), 9, "{log}");
    assert_eq!(log.matches("restart in 1s").count(), 2);
}

#[tokio::test]
async fn the_old_service_starts_one_host_at_a_time() {
    let mut command = supervisor(SECOND, || {}).await;
    let log = stopped(command.env("NOTIFY_SOCKET", "service"), 1).await;
    assert_eq!(log.matches("Host started").count(), 1);
    assert!(!log.contains("restart in "));
}

#[tokio::test]
async fn the_new_service_leaves_restarts_to_the_watchdog() {
    let mut command = supervisor(SECOND, || {}).await;
    command
        .env("NOTIFY_SOCKET", "service")
        .env("LYRACORE_RESTART", "watchdog");
    let log = stopped(&mut command, 78).await;
    assert_eq!(log.matches("Host started").count(), 8);
}

#[tokio::test]
async fn a_refusal_stops_the_supervisor_at_once() {
    let log = stopped(&mut supervisor(SECOND, || process::exit(78)).await, 78).await;
    assert_eq!(log.matches("Host started").count(), 1);
    assert!(!log.contains("restart in "));
}

#[tokio::test]
#[cfg(target_os = "linux")]
async fn a_full_log_disk_does_not_stop_the_supervisor_early() {
    let mut command = supervisor(SECOND, || {}).await;
    command.stderr(
        fs::OpenOptions::new()
            .write(true)
            .open("/dev/full")
            .unwrap(),
    );
    let status = timeout(Duration::from_secs(5), command.status())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.code(), Some(78));
}

#[tokio::test]
async fn a_stop_during_the_wait_ends_the_supervisor_at_once() {
    let mut child = supervisor(Duration::from_secs(30), || {})
        .await
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    timeout(Duration::from_secs(5), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if line.contains("restart in ") {
                break;
            }
        }
        let pid = child.id().unwrap().to_string();
        assert!(
            Command::new("kill")
                .arg(pid)
                .status()
                .await
                .unwrap()
                .success()
        );
        assert_eq!(child.wait().await.unwrap().code(), Some(0));
    })
    .await
    .unwrap();
}
