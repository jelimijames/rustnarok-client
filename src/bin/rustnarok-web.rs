//! Serves the client to a browser: the page `tools/web.sh` builds, the game's data a file at a time as the client asks
//! for them, and WebSockets passed on to the game's servers.
//!
//! `rustnarok-web [--data <client folder or DATA.INI>] [--page target/web] [--server 127.0.0.1] [--listen 127.0.0.1:8088]`
//!
//! It answers this machine only unless `--listen` says otherwise (`0.0.0.0:8088`, for a phone on the same network):
//! whoever reaches it gets the game's data and its login, never another port or machine. A browser gives a page that
//! isn't on https or this machine no WebGPU: the client then draws with WebGL 2.

#[cfg(target_arch = "wasm32")]
fn main() {}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    web::main();
}

#[cfg(not(target_arch = "wasm32"))]
mod web {
    use std::collections::{BTreeSet, HashMap};
    use std::io::{self, BufRead, BufReader, Read, Write};
    use std::net::{Shutdown, TcpListener, TcpStream};
    use std::path::{Component, Path, PathBuf};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, UNIX_EPOCH};

    use rustnarok_client::grf::Grf;

    /// The game's servers: login, char and map. No other port is opened for a page.
    const PORTS: [u16; 3] = [6900, 6121, 5121];
    /// What a browser may read beside the archives: music, skins and the interface's font.
    const FOLDERS: [&str; 2] = ["BGM", "Skin"];
    const FONTS: [&str; 2] = ["tahoma.ttf", "malgun.ttf"];
    /// The most a scene's bundle holds.
    const BUNDLE_MOST: usize = 64 << 20;
    /// A client asks in lines far shorter than this.
    const LINE_MOST: u64 = 16 << 10;

    struct Site {
        grf: Grf,
        folder: PathBuf,
        page: PathBuf,
        server: String,
        /// What the data is: another one makes browsers forget the files they kept.
        version: String,
        /// The index of the data's paths, gzipped.
        index: Vec<u8>,
        /// The files each scene (the start, a map) was seen to need, kept in `bundles` beside the page.
        needs: Mutex<HashMap<String, BTreeSet<String>>>,
        bundles: PathBuf,
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let (mut data, mut page, mut server, mut listen) =
            ("../dev/client/DATA.INI".to_owned(), "target/web".to_owned(), "127.0.0.1".to_owned(), "127.0.0.1:8088".to_owned());
        while let Some(name) = args.next() {
            let into = match name.as_str() {
                "--data" => &mut data,
                "--page" => &mut page,
                "--server" => &mut server,
                "--listen" => &mut listen,
                _ => return eprintln!("rustnarok-web: no option {name}; see src/bin/rustnarok-web.rs"),
            };
            let Some(value) = args.next() else { return eprintln!("rustnarok-web: {name} needs a value") };
            *into = value;
        }
        let mut ini = PathBuf::from(&data);
        if ini.is_dir() {
            ini.push(if ini.join("DATA.INI").is_file() { "DATA.INI" } else { "data.grf" });
        }
        let folder = ini.parent().map_or_else(|| ".".into(), Path::to_owned);
        let opened = if ini.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("ini")) { Grf::open_data_ini(&ini, None) } else { Grf::open(&ini) };
        let mut grf = opened.unwrap_or_else(|error| panic!("{}: {error}", ini.display()));
        grf.add_overlay(&folder);
        let paths: Vec<&str> = grf.paths().collect();
        eprintln!("{} files of data", paths.len());
        let index = gzip(paths.join("\n").as_bytes());
        let page = PathBuf::from(page);
        let site = Site { version: version(&folder, &index), index, needs: Mutex::default(), bundles: page.join("../web-bundles"), grf, folder, page, server };
        let site = Arc::new(site);
        let listener = TcpListener::bind(&listen).unwrap_or_else(|error| panic!("{listen}: {error}"));
        eprintln!("the client is at http://{listen}/");
        for stream in listener.incoming().flatten() {
            let site = site.clone();
            std::thread::spawn(move || {
                // A browser that left mid-answer is no news.
                let _ = site.serve(stream);
            });
        }
    }

    /// Changes with the archives, their loose files, and any of them drawn anew.
    fn version(folder: &Path, index: &[u8]) -> String {
        fn newest(folder: &Path, depth: usize) -> u64 {
            let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
            entries
                .map(|entry| {
                    let own = entry.metadata().ok().and_then(|data| Some(data.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs()));
                    let below = if depth > 0 && entry.file_type().is_ok_and(|kind| kind.is_dir()) { newest(&entry.path(), depth - 1) } else { 0 };
                    own.unwrap_or(0).max(below)
                })
                .max()
                .unwrap_or(0)
        }
        let time = ["data", "System", "SystemEN", "HD2D"].map(|name| newest(&folder.join(name), 3)).into_iter().chain([newest(folder, 0)]).max().unwrap_or(0);
        format!("{time:x}-{:x}", index.len())
    }

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        packed.write_all(bytes).and_then(|()| packed.finish()).expect("gzip in memory")
    }

    /// Undoes a URL's `%xx`.
    fn plain(text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let code = bytes.get(at + 1..at + 3).filter(|_| bytes[at] == b'%');
            match code.and_then(|code| u8::from_str_radix(std::str::from_utf8(code).ok()?, 16).ok()) {
                Some(byte) => {
                    out.push(byte);
                    at += 3;
                }
                None => {
                    out.push(bytes[at]);
                    at += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    /// A relative path that stays under the folder it's joined to.
    fn inside(path: &str) -> Option<PathBuf> {
        let path = Path::new(path);
        path.components().all(|part| matches!(part, Component::Normal(_))).then(|| path.to_owned())
    }

    /// A scene's name as a file's.
    fn scene_name(name: &str) -> Option<&str> {
        (!name.is_empty() && name.len() < 40 && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-@".contains(&byte))).then_some(name)
    }

    struct Answer {
        status: &'static str,
        kind: &'static str,
        body: Vec<u8>,
        gzipped: bool,
        /// Never changes under its address (which has the data's version in it).
        kept: bool,
    }

    impl Answer {
        fn of(kind: &'static str, body: Vec<u8>) -> Self {
            Self { status: "200 OK", kind, body, gzipped: false, kept: false }
        }

        fn missing() -> Self {
            Self { status: "404 Not Found", ..Self::of("text/plain", Vec::new()) }
        }
    }

    impl Site {
        fn serve(&self, mut stream: TcpStream) -> io::Result<()> {
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(Duration::from_secs(120)))?;
            let mut reader = BufReader::new(stream.try_clone()?);
            loop {
                let mut line = String::new();
                if reader.by_ref().take(LINE_MOST).read_line(&mut line)? == 0 {
                    return Ok(());
                }
                let mut words = line.split_whitespace();
                let (method, target) = (words.next().unwrap_or_default().to_owned(), words.next().unwrap_or_default().to_owned());
                let mut headers = HashMap::new();
                loop {
                    let mut line = String::new();
                    if reader.by_ref().take(LINE_MOST).read_line(&mut line)? == 0 || line.trim().is_empty() {
                        break;
                    }
                    if let Some((name, value)) = line.split_once(':') {
                        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
                    }
                    if headers.len() > 100 {
                        return Ok(());
                    }
                }
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let path = plain(path);
                if let Some(port) = path.strip_prefix("/ws/") {
                    return self.pass_on(stream, reader, port, &headers);
                }
                let answer =
                    if method == "GET" { self.answer(&path, query, &headers) } else { Answer { status: "405 Method Not Allowed", ..Answer::missing() } };
                let mut head = format!("HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\n", answer.status, answer.kind, answer.body.len());
                head += if answer.kept { "Cache-Control: private, max-age=31536000, immutable\r\n" } else { "Cache-Control: no-cache\r\n" };
                if answer.gzipped {
                    head += "Content-Encoding: gzip\r\n";
                }
                head += "X-Content-Type-Options: nosniff\r\nCross-Origin-Resource-Policy: same-origin\r\n\r\n";
                stream.write_all(head.as_bytes())?;
                stream.write_all(&answer.body)?;
            }
        }

        fn answer(&self, path: &str, query: &str, headers: &HashMap<String, String>) -> Answer {
            if path == "/version" {
                return Answer::of("text/plain", self.version.clone().into_bytes());
            }
            if path == "/index" {
                return Answer { gzipped: true, kept: true, ..Answer::of("text/plain; charset=utf-8", self.index.clone()) };
            }
            let bytes = |body: io::Result<Vec<u8>>| {
                body.map_or_else(|_| Answer::missing(), |body| Answer { kept: true, ..Answer::of("application/octet-stream", body) })
            };
            if let Some(file) = path.strip_prefix("/data/") {
                let answer = self.grf.read(file);
                if answer.is_ok()
                    && let Some(scene) = headers.get("x-scene").and_then(|scene| scene_name(scene))
                {
                    self.learn(scene, file);
                }
                return bytes(answer);
            }
            if let Some(file) = path.strip_prefix("/loose/") {
                return bytes(self.grf.read_loose(file));
            }
            if let Some(file) = path.strip_prefix("/disk/") {
                return bytes(self.disk(file).ok_or_else(|| io::ErrorKind::NotFound.into()).and_then(std::fs::read));
            }
            if let Some(folder) = path.strip_prefix("/list/") {
                return Answer::of("text/plain; charset=utf-8", self.listing(folder).join("\n").into_bytes());
            }
            if let Some(scene) = path.strip_prefix("/bundle/").and_then(scene_name) {
                return Answer { gzipped: true, ..Answer::of("application/octet-stream", self.bundle(scene, query)) };
            }
            self.page_file(path, headers)
        }

        fn page_file(&self, path: &str, headers: &HashMap<String, String>) -> Answer {
            let name = if path == "/" { "index.html" } else { path.trim_start_matches('/') };
            let Some(file) = inside(name).map(|name| self.page.join(name)) else { return Answer::missing() };
            let kind = match file.extension().and_then(|kind| kind.to_str()) {
                Some("html") => "text/html; charset=utf-8",
                Some("js") => "text/javascript; charset=utf-8",
                Some("wasm") => "application/wasm",
                Some("json" | "webmanifest") => "application/manifest+json",
                Some("png") => "image/png",
                _ => return Answer::missing(),
            };
            let Ok(body) = std::fs::read(file) else { return Answer::missing() };
            let gzipped = body.len() > 4096 && headers.get("accept-encoding").is_some_and(|ways| ways.contains("gzip"));
            Answer { gzipped, ..Answer::of(kind, if gzipped { gzip(&body) } else { body }) }
        }

        /// A file beside the client that a browser may have.
        fn disk(&self, file: &str) -> Option<PathBuf> {
            if let Some(font) = file.strip_prefix("fonts/").filter(|font| FONTS.contains(font)) {
                return Some(Path::new(&std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into())).join("Fonts").join(font));
            }
            let path = inside(file)?;
            let top = path.components().next()?.as_os_str().to_str()?;
            FOLDERS.contains(&top).then(|| self.folder.join(&path))
        }

        /// The files under a folder a browser may read, from it on.
        fn listing(&self, folder: &str) -> Vec<String> {
            fn walk(folder: &Path, before: &str, found: &mut Vec<String>) {
                for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                    let name = format!("{before}{}", entry.file_name().to_string_lossy());
                    if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                        walk(&entry.path(), &format!("{name}/"), found);
                    } else {
                        found.push(name);
                    }
                }
            }
            let mut found = Vec::new();
            if let Some(folder) = self.disk(folder.trim_end_matches('/')) {
                walk(&folder, "", &mut found);
            }
            found
        }

        fn needs_file(&self, scene: &str) -> PathBuf {
            self.bundles.join(format!("{scene}.txt"))
        }

        /// The files a scene needs, as seen so far.
        fn needed(&self, scene: &str) -> BTreeSet<String> {
            let mut needs = self.needs.lock().unwrap();
            let read = || std::fs::read_to_string(self.needs_file(scene)).map_or_else(|_| BTreeSet::new(), |text| text.lines().map(str::to_owned).collect());
            needs.entry(scene.to_owned()).or_insert_with(read).clone()
        }

        fn learn(&self, scene: &str, file: &str) {
            if file.contains('\n') || self.needed(scene).contains(file) {
                return;
            }
            if let Some(files) = self.needs.lock().unwrap().get_mut(scene) {
                files.insert(file.to_owned());
            }
            let _ = std::fs::create_dir_all(&self.bundles);
            if let Ok(mut list) = std::fs::OpenOptions::new().create(true).append(true).open(self.needs_file(scene)) {
                let _ = writeln!(list, "{file}");
            }
        }

        /// What a scene needs in one piece, gzipped: each file's path and its bytes, a length before both. A map leaves out
        /// what the start brought (`?start`).
        fn bundle(&self, scene: &str, query: &str) -> Vec<u8> {
            let had = if query.contains("start") { self.needed("start") } else { BTreeSet::new() };
            let mut whole = Vec::new();
            for file in self.needed(scene).difference(&had) {
                let Ok(bytes) = self.grf.read(file) else { continue };
                if whole.len() + bytes.len() > BUNDLE_MOST {
                    break;
                }
                for part in [file.as_bytes(), &bytes] {
                    whole.extend((part.len() as u32).to_le_bytes());
                    whole.extend(part);
                }
            }
            gzip(&whole)
        }

        /// Turns the connection into a WebSocket and passes its bytes to one of the game's servers and back.
        fn pass_on(&self, mut stream: TcpStream, reader: BufReader<TcpStream>, port: &str, headers: &HashMap<String, String>) -> io::Result<()> {
            let header = |name: &str| headers.get(name).map(String::as_str).unwrap_or_default();
            let port = port.parse().ok().filter(|port| PORTS.contains(port));
            // Only our own page may: another site's could else play through whoever has it open.
            let ours = header("origin").split_once("://").is_some_and(|(_, host)| host == header("host"));
            let (Some(port), true, false) = (port, ours, header("sec-websocket-key").is_empty()) else {
                return stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            };
            let Ok(game) = TcpStream::connect((self.server.as_str(), port)) else {
                return stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            };
            game.set_nodelay(true)?;
            let accepted = accept(header("sec-websocket-key"));
            stream.write_all(
                format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accepted}\r\n\r\n").as_bytes(),
            )?;
            // The client pings the servers itself every 12 s; a phone asleep hears nothing for a while.
            stream.set_read_timeout(None)?;
            let (mut down, mut from_game) = (stream.try_clone()?, game.try_clone()?);
            let downward = std::thread::spawn(move || {
                let mut bytes = vec![0; 32 << 10];
                while let Ok(size @ 1..) = from_game.read(&mut bytes) {
                    if down.write_all(&frame(&bytes[..size])).is_err() {
                        break;
                    }
                }
                let _ = down.write_all(&[0x88, 0]);
                let _ = down.shutdown(Shutdown::Both);
            });
            let upward = pass_up(reader, &game);
            let _ = game.shutdown(Shutdown::Both);
            let _ = downward.join();
            upward
        }
    }

    /// Passes what the page sends to the game until either closes.
    fn pass_up(mut reader: impl Read, mut game: &TcpStream) -> io::Result<()> {
        while let Some(bytes) = unframe(&mut reader)? {
            game.write_all(&bytes)?;
        }
        Ok(())
    }

    /// The WebSocket greeting's answer to a key.
    fn accept(key: &str) -> String {
        let digest = sha1_smol::Sha1::from(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11")).digest().bytes();
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut text = String::new();
        for part in digest.chunks(3) {
            let bits = part.iter().fold(0u32, |bits, &byte| bits << 8 | u32::from(byte)) << (8 * (3 - part.len()));
            for letter in 0..4 {
                text.push(if letter <= part.len() { LETTERS[(bits >> (18 - 6 * letter) & 63) as usize] as char } else { '=' });
            }
        }
        text
    }

    /// Bytes as one binary WebSocket message.
    fn frame(bytes: &[u8]) -> Vec<u8> {
        let mut whole = vec![0x82];
        match bytes.len() {
            size @ 0..126 => whole.push(size as u8),
            size => {
                whole.push(126);
                whole.extend(u16::try_from(size).expect("a read's worth").to_be_bytes());
            }
        }
        whole.extend(bytes);
        whole
    }

    /// The next WebSocket frame's bytes (none in a ping or an answer to one); None once the page closes.
    fn unframe(reader: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
        let mut head = [0; 2];
        reader.read_exact(&mut head)?;
        let size = match head[1] & 0x7F {
            126 => {
                let mut size = [0; 2];
                reader.read_exact(&mut size)?;
                u64::from(u16::from_be_bytes(size))
            }
            127 => {
                let mut size = [0; 8];
                reader.read_exact(&mut size)?;
                u64::from_be_bytes(size)
            }
            size => size.into(),
        };
        // A page's frames are masked, and the client's packets are far smaller.
        if head[1] & 0x80 == 0 || size > 1 << 20 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut mask = [0; 4];
        reader.read_exact(&mut mask)?;
        let mut bytes = vec![0; size as usize];
        reader.read_exact(&mut bytes)?;
        for (at, byte) in bytes.iter_mut().enumerate() {
            *byte ^= mask[at % 4];
        }
        Ok(match head[0] & 0x0F {
            0..=2 => Some(bytes),
            8 => None,
            _ => Some(Vec::new()),
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn greets_as_the_standard_says() {
            // RFC 6455's own example.
            assert_eq!(accept("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
        }

        #[test]
        fn reads_masked_messages_and_the_close() {
            let mut sent: Vec<u8> = vec![0x82, 0x83, 1, 2, 3, 4, b'a' ^ 1, b'b' ^ 2, b'c' ^ 3, 0x89, 0x80, 0, 0, 0, 0, 0x88, 0x80, 0, 0, 0, 0];
            let mut reader = &sent[..];
            assert_eq!(unframe(&mut reader).unwrap().unwrap(), b"abc");
            assert_eq!(unframe(&mut reader).unwrap().unwrap(), b"", "a ping");
            assert!(unframe(&mut reader).unwrap().is_none());
            sent[1] = 3;
            assert!(unframe(&mut &sent[..]).is_err(), "a page masks what it sends");
            assert_eq!(frame(&[7; 300])[..4], [0x82, 126, 1, 44]);
        }

        #[test]
        fn paths_stay_inside() {
            assert_eq!(plain("/data/a%5Cb%20%E0%B8%81%zz"), "/data/a\\b ก%zz");
            assert!(inside("BGM/08.mp3").is_some());
            for path in ["../accounts.txt", "/etc/passwd", "BGM/../../x", r"C:\Windows\win.ini", r"BGM\..\..\x"] {
                assert!(inside(path).is_none(), "{path}");
            }
            assert!(scene_name("prt_fild08").is_some() && scene_name("../x").is_none() && scene_name("").is_none());
        }
    }
}
