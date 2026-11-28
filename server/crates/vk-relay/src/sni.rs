//! Reads the server name a phone asks for, from the first bytes of its TLS handshake
//! (the ClientHello), without decrypting anything. The relay needs only this to know which
//! office the phone wants; everything after it is forwarded as it is.

/// The most ClientHello bytes the relay will hold before giving up on a connection.
pub const MAX_HELLO: usize = 16 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Hello {
    /// More bytes are needed.
    Partial,
    /// The whole ClientHello has arrived; `sni` is the requested name, if any.
    Done {
        sni: Option<String>,
        consumed: usize,
    },
    /// Not a TLS ClientHello, or malformed.
    Bad(&'static str),
}

/// Look at the bytes received so far. TLS records are joined until the ClientHello is complete.
pub fn parse(buf: &[u8]) -> Hello {
    // Collect handshake bytes from consecutive handshake records.
    let mut hs = Vec::new();
    let mut at = 0;
    loop {
        if buf.len() < at + 5 {
            return Hello::Partial;
        }
        if buf[at] != 0x16 {
            return Hello::Bad("not a TLS handshake");
        }
        if buf[at + 1] != 0x03 {
            return Hello::Bad("unknown TLS record version");
        }
        let len = u16::from_be_bytes([buf[at + 3], buf[at + 4]]) as usize;
        if len == 0 || len > 16 * 1024 + 256 {
            return Hello::Bad("bad TLS record length");
        }
        if buf.len() < at + 5 + len {
            return Hello::Partial;
        }
        hs.extend_from_slice(&buf[at + 5..at + 5 + len]);
        at += 5 + len;
        if hs.len() >= 4 {
            if hs[0] != 0x01 {
                return Hello::Bad("first handshake message is not a ClientHello");
            }
            let need = 4 + (((hs[1] as usize) << 16) | ((hs[2] as usize) << 8) | hs[3] as usize);
            if need > MAX_HELLO {
                return Hello::Bad("ClientHello too large");
            }
            if hs.len() >= need {
                return match server_name(&hs[4..need]) {
                    Ok(sni) => Hello::Done { sni, consumed: at },
                    Err(e) => Hello::Bad(e),
                };
            }
        }
        if at > MAX_HELLO + 5 {
            return Hello::Bad("ClientHello too large");
        }
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        if self.0.len() < n {
            return Err("ClientHello is cut short");
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<usize, &'static str> {
        Ok(self.take(1)?[0] as usize)
    }
    fn u16(&mut self) -> Result<usize, &'static str> {
        let b = self.take(2)?;
        Ok(((b[0] as usize) << 8) | b[1] as usize)
    }
}

fn server_name(body: &[u8]) -> Result<Option<String>, &'static str> {
    let mut r = Reader(body);
    r.take(2 + 32)?; // legacy version, random
    let n = r.u8()?;
    r.take(n)?; // session id
    let n = r.u16()?;
    r.take(n)?; // cipher suites
    let n = r.u8()?;
    r.take(n)?; // compression methods
    if r.0.is_empty() {
        return Ok(None);
    }
    let n = r.u16()?;
    let mut ext = Reader(r.take(n)?);
    while !ext.0.is_empty() {
        let typ = ext.u16()?;
        let len = ext.u16()?;
        let data = ext.take(len)?;
        if typ != 0 {
            continue;
        }
        let mut list = Reader(data);
        let n = list.u16()?;
        let mut names = Reader(list.take(n)?);
        while !names.0.is_empty() {
            let kind = names.u8()?;
            let len = names.u16()?;
            let name = names.take(len)?;
            if kind == 0 {
                let s = std::str::from_utf8(name).map_err(|_| "server name is not text")?;
                if s.is_empty()
                    || s.len() > 253
                    || !s
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
                {
                    return Err("server name is not a host name");
                }
                return Ok(Some(s.to_ascii_lowercase()));
            }
        }
    }
    Ok(None)
}

/// The office route id inside a server name: the first label, 32 hex characters, and the rest
/// must be the relay's own phone domain.
pub fn route_of(sni: &str, phone_domain: &str) -> Option<String> {
    let (first, rest) = sni.split_once('.')?;
    if first.len() != 32 || !first.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if !rest.eq_ignore_ascii_case(phone_domain) {
        return None;
    }
    Some(first.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello_with_sni(name: &str) -> Vec<u8> {
        let mut body = vec![0x03, 0x03];
        body.extend([7u8; 32]);
        body.push(0); // session id
        body.extend([0, 2, 0x13, 0x01]); // one cipher suite
        body.extend([1, 0]); // null compression
        let mut sni = Vec::new();
        let n = name.len() as u16;
        sni.extend((n + 3).to_be_bytes());
        sni.push(0);
        sni.extend(n.to_be_bytes());
        sni.extend(name.as_bytes());
        let mut ext = vec![0, 0];
        ext.extend((sni.len() as u16).to_be_bytes());
        ext.extend(sni);
        // An unrelated extension first, so the walk is tested.
        let mut exts = vec![0, 0x2b, 0, 3, 2, 3, 4];
        exts.extend(ext);
        body.extend((exts.len() as u16).to_be_bytes());
        body.extend(exts);
        let mut hs = vec![1];
        hs.extend(&(body.len() as u32).to_be_bytes()[1..]);
        hs.extend(body);
        hs
    }

    fn records(hs: &[u8], split: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for part in hs.chunks(split) {
            out.extend([0x16, 3, 1]);
            out.extend((part.len() as u16).to_be_bytes());
            out.extend(part);
        }
        out
    }

    #[test]
    fn reads_the_name_whole_and_in_pieces() {
        let hs = hello_with_sni("0123456789ABCDEF0123456789abcdef.r.example.in");
        for split in [hs.len(), 40, 7] {
            let wire = records(&hs, split);
            for cut in 0..wire.len() {
                assert_eq!(
                    parse(&wire[..cut]),
                    Hello::Partial,
                    "split {split} cut {cut}"
                );
            }
            let mut more = wire.clone();
            more.extend(b"application bytes");
            match parse(&more) {
                Hello::Done { sni, consumed } => {
                    assert_eq!(
                        sni.as_deref(),
                        Some("0123456789abcdef0123456789abcdef.r.example.in")
                    );
                    assert_eq!(consumed, wire.len());
                }
                other => panic!("{other:?}"),
            }
        }
    }

    #[test]
    fn refuses_what_is_not_a_hello() {
        assert!(matches!(parse(b"GET / HTTP/1.1\r\n\r\n"), Hello::Bad(_)));
        assert!(matches!(parse(&[0x16, 3, 1, 0, 0]), Hello::Bad(_)));
        let mut bad = records(&hello_with_sni("a.b"), 1000);
        bad[5] = 2; // ServerHello
        assert!(matches!(parse(&bad), Hello::Bad(_)));
        assert!(matches!(
            parse(&records(&hello_with_sni("evil host"), 1000)),
            Hello::Bad(_)
        ));
    }

    #[test]
    fn routes_only_for_our_domain() {
        let id = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            route_of(&format!("{id}.r.example.in"), "r.example.in").as_deref(),
            Some(id)
        );
        assert_eq!(route_of(&format!("{id}.other.in"), "r.example.in"), None);
        assert_eq!(route_of("short.r.example.in", "r.example.in"), None);
        assert_eq!(route_of("r.example.in", "r.example.in"), None);
    }
}
