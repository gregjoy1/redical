use anyhow::{bail, Context, Result};

use redis::{Connection, RedisError};
use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// Ensure child process is killed both on normal exit and when panicking due to a failed test.
pub struct ChildGuard {
    name: &'static str,
    child: std::process::Child,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Err(e) = self.child.kill() {
            println!("Could not kill {}: {e}", self.name);
        }

        if let Err(e) = self.child.wait() {
            println!("Could not wait for {}: {e}", self.name);
        }
    }
}

const DEFAULT_TEST_PORT: u16 = 6480;

/// Port for the main test redis server. Set `REDICAL_TEST_PORT` to run separate test runs at
/// the same time. The restore test server uses this port + 1.
pub fn test_port() -> u16 {
    match std::env::var("REDICAL_TEST_PORT") {
        Ok(port) => port
            .parse()
            .unwrap_or_else(|_| panic!("REDICAL_TEST_PORT is not a valid port: {port}")),
        Err(_) => DEFAULT_TEST_PORT,
    }
}

/// `LAST-MODIFIED` value the server gives a command sent straight after this call.
///
/// The server stamps the current time to the second. Waiting for the start of the next second
/// stops the clock ticking over between this call and the server handling the command.
pub fn expected_default_last_modified() -> String {
    let millis_into_second = chrono::Utc::now().timestamp_subsec_millis();

    thread::sleep(Duration::from_millis(u64::from(1_000 - millis_into_second)));

    format!(
        "LAST-MODIFIED:{}",
        chrono::Utc::now().format("%Y%m%dT%H%M%SZ")
    )
}

/// Temporary directory that holds the RDB dumps of the test redis servers for one test run.
/// The directory is removed when this guard drops.
pub struct TestDumpDir {
    path: PathBuf,
}

impl TestDumpDir {
    pub fn create() -> Result<Self> {
        let path = test_dump_dir_path();

        // A previous run with the same process id may have been killed before it could clean up.
        if fs::metadata(&path).is_ok() {
            fs::remove_dir_all(&path)
                .with_context(|| format!("Removing old test dump dir: {}", path.display()))?;
        }

        fs::create_dir_all(&path)
            .with_context(|| format!("Creating test dump dir: {}", path.display()))?;

        Ok(TestDumpDir { path })
    }
}

impl Drop for TestDumpDir {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.path) {
            println!("Could not remove {}: {e}", self.path.display());
        }
    }
}

// Every server in one test run shares this directory, so the restore test server loads the dump
// that the main test server saved.
fn test_dump_dir_path() -> PathBuf {
    std::env::temp_dir().join(format!("redical-test-{}", std::process::id()))
}

/// Copy a committed fixture from `tests/fixtures` into the test dump dir, so a test redis server
/// can load it without changing the committed file. Returns the copied file name.
pub fn copy_fixture_to_test_dump_dir(fixture_path: &str) -> Result<String> {
    let source_path: PathBuf = [
        std::env::current_dir()?,
        PathBuf::from("tests/fixtures"),
        PathBuf::from(fixture_path),
    ]
    .iter()
    .collect();

    let file_name = source_path
        .file_name()
        .with_context(|| format!("Fixture path has no file name: {}", source_path.display()))?
        .to_string_lossy()
        .to_string();

    fs::copy(&source_path, test_dump_dir_path().join(&file_name))
        .with_context(|| format!("Copying fixture: {}", source_path.display()))?;

    Ok(file_name)
}

pub fn start_redis_server_with_module(module_name: &str, port: u16) -> Result<ChildGuard> {
    start_redis_server(module_name, port, None)
}

/// Start a test redis server that loads its RDB dump from `dbfilename` in the test dump dir.
pub fn start_redis_server_with_module_and_dump_file(
    module_name: &str,
    port: u16,
    dbfilename: &str,
) -> Result<ChildGuard> {
    start_redis_server(module_name, port, Some(dbfilename))
}

fn start_redis_server(
    module_name: &str,
    port: u16,
    dbfilename: Option<&str>,
) -> Result<ChildGuard> {
    let extension = if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };

    let profile = if cfg!(not(debug_assertions)) {
        "release"
    } else {
        "debug"
    };

    let module_path: PathBuf = [
        std::env::current_dir()?,
        PathBuf::from(format!("target/{profile}/lib{module_name}.{extension}")),
    ]
    .iter()
    .collect();

    let test_config_path: PathBuf = [
        std::env::current_dir()?,
        PathBuf::from("tests/redis_test_config.conf"),
    ]
    .iter()
    .collect();

    assert!(fs::metadata(&test_config_path)
        .with_context(|| format!("Loading redis test config: {}", test_config_path.display()))?
        .is_file());

    assert!(fs::metadata(&module_path)
        .with_context(|| format!("Loading redis module: {} (prepend `cargo build &&` to `cargo test` to ensure artifacts exist)", module_path.display()))?
        .is_file());

    let test_config_path = format!("{}", test_config_path.display());
    let module_path = format!("{}", module_path.display());
    let dump_dir = test_dump_dir_path();

    assert!(fs::metadata(&dump_dir)
        .with_context(|| format!(
            "Loading test dump dir: {} (create it with `TestDumpDir::create`)",
            dump_dir.display()
        ))?
        .is_dir());

    let dump_dir = format!("{}", dump_dir.display());

    let port_arg = port.to_string();

    let mut args = vec![
        test_config_path.as_str(),
        "--port",
        port_arg.as_str(),
        "--loadmodule",
        module_path.as_str(),
        "--dir",
        dump_dir.as_str(),
    ];

    if let Some(dbfilename) = dbfilename {
        args.extend(["--dbfilename", dbfilename]);
    }

    let mut redis_server = Command::new("redis-server")
        .args(args)
        .spawn()
        .map(|child| ChildGuard {
            name: "redis-server",
            child,
        })?;

    wait_until_ready(&mut redis_server, port)?;

    Ok(redis_server)
}

const SERVER_READY_TIMEOUT: Duration = Duration::from_secs(10);

// Without this bound, a server that exits at startup (for example, because it cannot read its RDB
// dump) leaves the tests retrying the connection forever.
fn wait_until_ready(redis_server: &mut ChildGuard, port: u16) -> Result<()> {
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}/"))?;
    let deadline = Instant::now() + SERVER_READY_TIMEOUT;

    loop {
        if let Some(status) = redis_server.child.try_wait()? {
            bail!(
                "redis-server on port {port} exited with {status} before it accepted connections. \
                 Its log above shows why, for example an RDB dump it cannot read."
            );
        }

        if let Ok(mut connection) = client.get_connection() {
            if redis::cmd("PING").query::<String>(&mut connection).is_ok() {
                return Ok(());
            }
        }

        if Instant::now() >= deadline {
            bail!(
                "redis-server on port {port} did not answer PING within {} seconds",
                SERVER_READY_TIMEOUT.as_secs()
            );
        }

        std::thread::sleep(Duration::from_millis(50));
    }
}

// redis 1.x quotes the error code when displaying a server error, e.g. `"Error": detail`.
// Rebuild the unquoted `code: detail` format that the test assertions expect.
pub fn redis_error_message(error: &RedisError) -> String {
    match (error.code(), error.detail()) {
        (Some(code), Some(detail)) => format!("{code}: {detail}"),
        _ => error.to_string(),
    }
}

// Get connection to Redis
pub fn get_redis_connection(port: u16) -> Result<Connection> {
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}/"))?;
    let deadline = Instant::now() + SERVER_READY_TIMEOUT;

    loop {
        match client.get_connection() {
            Ok(connection) => return Ok(connection),

            Err(error) if error.is_connection_refusal() && Instant::now() < deadline => {
                // Redis not ready yet, sleep and retry
                std::thread::sleep(Duration::from_millis(50));
            }

            Err(error) => return Err(error.into()),
        }
    }
}

pub fn listen_for_keyspace_events(
    port: u16,
    mut handler: impl FnMut(&mut Arc<Mutex<VecDeque<redis::Msg>>>) -> Result<()>,
) -> Result<()> {
    let (kill_tx, kill_rx): (mpsc::Sender<()>, mpsc::Receiver<()>) = mpsc::channel();

    let mut message_queue = Arc::new(Mutex::new(VecDeque::new()));
    let thread_message_queue = message_queue.clone();

    let mut connection = get_redis_connection(port).unwrap();

    // Enable keyspace pub/sub events:
    // * K - Keyspace events, published with __keyspace@<db>__ prefix.
    // * e - Evicted events (events generated when a key is evicted for maxmemory)
    // * g - Generic commands (non-type specific) like DEL, EXPIRE, RENAME, ...
    // * d - Module key type events
    //
    // Also set in tests/redis_test_config.conf
    redis::cmd("CONFIG")
        .arg("SET")
        .arg(b"notify-keyspace-events")
        .arg("Kegd")
        .exec(&mut connection)?;

    let join_handle = thread::spawn(move || {
        let mut pub_sub = connection.as_pubsub();

        pub_sub.psubscribe("__key*__:*").unwrap();

        let _ = pub_sub.set_read_timeout(Some(Duration::new(0, 500)));

        loop {
            if kill_rx.try_recv().is_ok() {
                break;
            }

            match pub_sub.get_message() {
                Ok(message) => {
                    thread_message_queue.lock().unwrap().push_back(message);
                }

                Err(error) if error.is_timeout() => {}

                Err(error) => {
                    panic!("Redis pub/sub listener get_message error: #{error}");
                }
            }
        }
    });

    // Give the pub/sub listener thread a moment to get started...
    std::thread::sleep(std::time::Duration::from_millis(50));

    handler(&mut message_queue)?;

    kill_tx.send(()).unwrap();
    join_handle.join().unwrap();

    Ok(())
}
