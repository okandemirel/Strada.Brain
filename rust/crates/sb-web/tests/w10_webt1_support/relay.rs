//! A loopback relay. The portal is built with the dashboard's port and the dashboard with the
//! portal's; both bind port 0, so the portal is given the relay's and the relay is pointed at
//! the dashboard once it listens. Bytes pass unchanged.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

pub struct Relay {
    port: u16,
    target: Arc<AtomicU16>,
}

fn pump(mut from: TcpStream, mut to: TcpStream) {
    let mut buffer = [0; 4096];
    loop {
        match from.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                if to.write_all(&buffer[..read]).is_err() {
                    break;
                }
            }
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}

impl Relay {
    pub fn start() -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let target = Arc::new(AtomicU16::new(0));
        let to = target.clone();
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let Ok(server) =
                    TcpStream::connect((Ipv4Addr::LOCALHOST, to.load(Ordering::SeqCst)))
                else {
                    continue;
                };
                let (back, forth) = (client.try_clone().unwrap(), server.try_clone().unwrap());
                std::thread::spawn(move || pump(client, server));
                std::thread::spawn(move || pump(forth, back));
            }
        });
        Relay { port, target }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn point_at(&self, port: u16) {
        self.target.store(port, Ordering::SeqCst);
    }
}
