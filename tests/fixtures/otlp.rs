//! A loopback OTLP/HTTP collector that remembers what it was sent.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::Value;

#[derive(Clone)]
pub struct Collector {
    pub endpoint: String,
    /// What every request is answered with.
    pub status: Arc<AtomicU16>,
    pub connections: Arc<AtomicUsize>,
    /// `(path, body)` of each request answered 200.
    accepted: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Collector {
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let collector = Self {
            endpoint: format!("http://{}", listener.local_addr().unwrap()),
            status: Arc::new(AtomicU16::new(200)),
            connections: Arc::default(),
            accepted: Arc::default(),
        };
        let shared = collector.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                shared.connections.fetch_add(1, Ordering::SeqCst);
                let shared = shared.clone();
                thread::spawn(move || shared.serve(stream));
            }
        });
        collector
    }

    fn serve(&self, stream: TcpStream) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut stream = stream;
        loop {
            let mut head = String::new();
            if reader.read_line(&mut head).unwrap_or(0) == 0 {
                return;
            }
            let path = head.split(' ').nth(1).unwrap_or_default().to_string();
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                if line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_err() {
                return;
            }
            let status = self.status.load(Ordering::SeqCst);
            if status == 200 {
                let body = serde_json::from_slice(&body).unwrap();
                self.accepted.lock().unwrap().push((path, body));
            }
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
            );
            if stream.write_all(reply.as_bytes()).is_err() {
                return;
            }
        }
    }

    pub fn bodies(&self, path: &str) -> Vec<Value> {
        let all = self.accepted.lock().unwrap();
        all.iter()
            .filter(|(p, _)| p == path)
            .map(|(_, b)| b.clone())
            .collect()
    }

    /// The envelope text of every log record, in arrival order.
    pub fn envelopes(&self) -> Vec<String> {
        self.bodies("/v1/logs")
            .iter()
            .flat_map(|b| {
                b["resourceLogs"][0]["scopeLogs"][0]["logRecords"]
                    .as_array()
                    .unwrap()
                    .clone()
            })
            .map(|r| r["body"]["stringValue"].as_str().unwrap().to_string())
            .collect()
    }
}
