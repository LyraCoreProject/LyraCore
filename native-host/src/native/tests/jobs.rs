use crate::host::native::{end_on_panic, log_lines, start_jobs};
use std::io::Write;
use std::process::Command;
use std::time::Duration;
use tracing_subscriber::fmt::MakeWriter;

const CHILD: &str = "LYRACORE_TEST_PANIC_IN_A_JOB";

/// The test runs itself once more as the Host whose job panics.
#[test]
fn a_job_never_waits_for_the_log_and_its_panic_ends_the_host_after_the_last_line() {
    if std::env::var_os(CHILD).is_some() {
        end_on_panic();
        start_jobs().unwrap();
        let slow = || {
            let thread = std::thread::current();
            let job = thread.name().is_some_and(|name| name.starts_with("jobs"));
            assert!(!job, "a job waits for the log");
            std::thread::sleep(Duration::from_millis(20));
            std::io::stdout()
        };
        let log = log_lines::Queued::new(slow);
        spacetimedb_engine::jobs::runtime().spawn(async move {
            log.make_writer().write_all(b"the first line\n").unwrap();
            let on_disk = move || log.make_writer().write_all(b"the last line\n");
            tokio::task::spawn_blocking(on_disk).await.unwrap().unwrap();
            panic!("the job is broken");
        });
        std::thread::sleep(Duration::from_secs(10));
        return;
    }
    let name = std::thread::current().name().unwrap().to_owned();
    let host = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let (out, error) = (
        String::from_utf8(host.stdout).unwrap(),
        String::from_utf8(host.stderr).unwrap(),
    );
    assert_eq!(host.status.code(), Some(1), "{out}{error}");
    assert!(
        out.contains("the first line\nthe last line"),
        "{out}{error}"
    );
    assert!(error.contains("the job is broken"), "{error}");
}
