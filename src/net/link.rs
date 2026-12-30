//! One connection to a game server: a TCP socket with a thread that reads it, or in a browser (which opens no TCP
//! sockets) a WebSocket to the web server the page came from, which passes the bytes on.

use std::io::{self, Read};

/// Reads one packet off the start of what came in.
type Reads = fn(&mut dyn Read) -> io::Result<Vec<u8>>;

#[cfg(not(target_arch = "wasm32"))]
mod tcp {
    use std::io::{self, Read, Write};
    use std::net::{Ipv4Addr, Shutdown, TcpStream};

    use super::Reads;

    pub struct Link(TcpStream);

    impl Link {
        pub fn connect(ip: [u8; 4], port: u16) -> io::Result<Self> {
            let stream = TcpStream::connect_timeout(&(Ipv4Addr::from(ip), port).into(), crate::net::CONNECT_TIMEOUT)?;
            stream.set_nodelay(true)?;
            Ok(Self(stream))
        }

        pub fn write_all(&mut self, packet: &[u8]) -> io::Result<()> {
            self.0.write_all(packet)
        }

        /// Hands every packet to `on` (the first `lead` bytes are no packet), and last the error that ended them.
        pub fn listen(&mut self, lead: usize, read: Reads, mut on: impl FnMut(io::Result<Vec<u8>>) + Send + 'static) -> io::Result<()> {
            let mut reader = self.0.try_clone()?;
            std::thread::spawn(move || {
                if let Err(error) = reader.read_exact(&mut vec![0; lead]) {
                    return on(Err(error));
                }
                loop {
                    let packet = read(&mut reader);
                    let over = packet.is_err();
                    on(packet);
                    if over {
                        break;
                    }
                }
            });
            Ok(())
        }

        #[cfg(test)]
        pub fn nodelay(&self) -> bool {
            self.0.nodelay().unwrap()
        }

        pub fn close(&self) {
            let _ = self.0.shutdown(Shutdown::Both);
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod socket {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    use wasm_bindgen::prelude::Closure;

    use super::{Reads, packets};
    use crate::web;

    pub struct Link {
        port: u16,
        /// What's written before `listen` opens the socket.
        early: Vec<u8>,
        open: Option<(web::Socket, Closure<dyn FnMut(Vec<u8>)>, Closure<dyn FnMut()>)>,
    }

    impl Link {
        /// The web server knows which machine the game's servers are on: only the port goes to it.
        pub fn connect(_: [u8; 4], port: u16) -> io::Result<Self> {
            Ok(Self { port, early: Vec::new(), open: None })
        }

        pub fn write_all(&mut self, packet: &[u8]) -> io::Result<()> {
            match &self.open {
                Some((socket, ..)) => socket.send(packet),
                None => self.early.extend_from_slice(packet),
            }
            Ok(())
        }

        pub fn listen(&mut self, lead: usize, read: Reads, on: impl FnMut(io::Result<Vec<u8>>) + Send + 'static) -> io::Result<()> {
            let on = Rc::new(RefCell::new(on));
            let (mut kept, mut lead, mut over) = (Vec::new(), lead, false);
            let told = on.clone();
            let heard = Closure::new(move |bytes: Vec<u8>| {
                if over {
                    return;
                }
                kept.extend_from_slice(&bytes);
                if kept.len() < lead {
                    return;
                }
                kept.drain(..std::mem::take(&mut lead));
                for packet in packets(&mut kept, read) {
                    over = packet.is_err();
                    told.borrow_mut()(packet);
                }
            });
            let closed = Closure::new(move || on.borrow_mut()(Err(io::ErrorKind::ConnectionReset.into())));
            let socket = web::connect(self.port, &heard, &closed);
            socket.send(&std::mem::take(&mut self.early));
            self.open = Some((socket, heard, closed));
            Ok(())
        }

        pub fn close(&self) {
            if let Some((socket, ..)) = &self.open {
                socket.close();
            }
        }
    }

    impl Drop for Link {
        fn drop(&mut self) {
            if let Some((socket, ..)) = &self.open {
                socket.forget();
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub use socket::Link;
#[cfg(not(target_arch = "wasm32"))]
pub use tcp::Link;

/// Takes the whole packets off the start of `kept`, leaving the start of one still to come; an unreadable one ends them.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn packets(kept: &mut Vec<u8>, read: Reads) -> Vec<io::Result<Vec<u8>>> {
    let mut found = Vec::new();
    let mut rest = &kept[..];
    while !rest.is_empty() {
        let mut ahead = rest;
        match read(&mut ahead) {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => break,
            packet => {
                let over = packet.is_err();
                found.push(packet);
                rest = ahead;
                if over {
                    break;
                }
            }
        }
    }
    let left = rest.len();
    kept.drain(..kept.len() - left);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A byte of length, then that many.
    fn read(reader: &mut dyn Read) -> io::Result<Vec<u8>> {
        let mut length = [0];
        reader.read_exact(&mut length)?;
        if length[0] == 255 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut packet = vec![0; length[0].into()];
        reader.read_exact(&mut packet)?;
        Ok(packet)
    }

    #[test]
    fn packets_come_out_whole_however_the_bytes_arrive() {
        let mut kept = vec![2, 7, 8, 1, 9, 3, 1];
        let whole: Vec<_> = packets(&mut kept, read).into_iter().map(Result::unwrap).collect();
        assert_eq!((whole, &kept[..]), (vec![vec![7, 8], vec![9]], &[3, 1][..]), "the third waits for the rest of it");
        kept.extend([2, 3]);
        assert_eq!(packets(&mut kept, read).pop().unwrap().unwrap(), [1, 2, 3]);
        assert!(kept.is_empty() && packets(&mut kept, read).is_empty());
        kept.extend([1, 5, 255, 1, 5]);
        let ended = packets(&mut kept, read);
        assert!(ended.len() == 2 && ended[0].is_ok() && ended[1].is_err(), "nothing is read past an unreadable one");
    }
}
