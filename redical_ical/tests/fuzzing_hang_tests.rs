#[cfg(test)]
mod tests {
    use redical_ical::properties::EventProperties;

    use std::str::FromStr;

    #[test]
    fn parse_ical_fuzzing_hang_test() {
        let hangs_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fuzz_finds/hangs/");

        let paths = std::fs::read_dir(hangs_dir).unwrap();

        for path in paths {
            let path = path.unwrap().path();

            let message: String = std::fs::read_to_string(&path).unwrap();

            let (done_tx, done_rx) = std::sync::mpsc::channel();

            let handle = std::thread::spawn(move || {
                let _ = EventProperties::from_str(message.as_str());

                done_tx.send(()).expect("Unable to send completion signal");
            });

            match done_rx.recv_timeout(std::time::Duration::from_millis(1000)) {
                Ok(_) => handle.join().expect("Thread panicked"),
                Err(_) => panic!("Thread took too long -- hang file: {}", path.display()),
            }
        }
    }
}
