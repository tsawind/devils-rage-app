//! What goes over the cable between two paired PCs (link/mod.rs): who's allowed, and that nobody
//! else can read it or join in.
//!
//! **Pairing** (once): both make a fresh key, swap the public halves and work out the same secret.
//! Six digits made from everything that was said show on both PCs; only if they're the same did
//! nobody sit in between. The side that starts promises its key before it sees the other's, so
//! the digits can't be tried out beforehand.
//! **Every connection after that**: both prove they have that secret, and a fresh key is made, so
//! an old recording of the traffic stays unreadable.
//! **Messages**: a length, then ChaCha20-Poly1305 with a counter: changed, repeated or dropped
//! messages end the connection.

use std::io::{Error, ErrorKind, Read, Write};
use std::net::TcpStream;

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305};
use ring::agreement::{agree_ephemeral, EphemeralPrivateKey, UnparsedPublicKey, X25519};
use ring::rand::{SecureRandom, SystemRandom};
use ring::{digest, hkdf, hmac};

const MAGIC: &[u8; 4] = b"DRL1";
/// One message at most (a key picture of a 4K client is well under it).
pub const MAX: usize = 8 * 1024 * 1024;

pub type Secret = [u8; 32];

fn bad(what: &str) -> Error {
    Error::new(ErrorKind::InvalidData, what.to_string())
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    SystemRandom::new().fill(&mut out).expect("the system gives random numbers");
    out
}

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn derive<const N: usize>(from: &[u8], salt: &[u8], what: &[&[u8]]) -> [u8; N] {
    let mut out = [0u8; N];
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(from).expand(what, Len(N)).and_then(|okm| okm.fill(&mut out)).expect("a short key");
    out
}

/// A connection where both sides know the keys: messages in order, unreadable to others.
pub struct Sealed {
    stream: TcpStream,
    send: LessSafeKey,
    recv: LessSafeKey,
    sent: u64,
    received: u64,
}

fn key(bytes: &[u8]) -> LessSafeKey {
    LessSafeKey::new(UnboundKey::new(&CHACHA20_POLY1305, bytes).expect("32 bytes"))
}

fn nonce(counter: u64) -> Nonce {
    let mut n = [0u8; 12];
    n[4..].copy_from_slice(&counter.to_be_bytes());
    Nonce::assume_unique_for_key(n)
}

/// The half that writes, for another thread.
pub struct Writer {
    stream: TcpStream,
    send: LessSafeKey,
    sent: u64,
}

pub struct Reader {
    stream: TcpStream,
    recv: LessSafeKey,
    received: u64,
}

impl Writer {
    /// `kind`: 1 = JSON, 2 = a picture.
    pub fn send(&mut self, kind: u8, body: &[u8]) -> std::io::Result<()> {
        let mut text = Vec::with_capacity(body.len() + 17);
        text.push(kind);
        text.extend_from_slice(body);
        if text.len() > MAX {
            return Err(bad("too big"));
        }
        self.send.seal_in_place_append_tag(nonce(self.sent), Aad::empty(), &mut text).map_err(|_| bad("sealing"))?;
        self.sent += 1;
        let mut out = Vec::with_capacity(text.len() + 4);
        out.extend_from_slice(&(text.len() as u32).to_be_bytes());
        out.extend_from_slice(&text);
        self.stream.write_all(&out)
    }
}

impl Reader {
    pub fn next(&mut self) -> std::io::Result<(u8, Vec<u8>)> {
        let mut len = [0u8; 4];
        self.stream.read_exact(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(17..=MAX + 16).contains(&len) {
            return Err(bad("length"));
        }
        let mut text = vec![0u8; len];
        self.stream.read_exact(&mut text)?;
        let open = self.recv.open_in_place(nonce(self.received), Aad::empty(), &mut text).map_err(|_| bad("not from the other PC"))?.len();
        self.received += 1;
        text.truncate(open);
        let kind = text.remove(0);
        Ok((kind, text))
    }
}

impl Sealed {
    fn new(stream: TcpStream, mine: &[u8; 32], theirs: &[u8; 32]) -> Sealed {
        Sealed { stream, send: key(mine), recv: key(theirs), sent: 0, received: 0 }
    }

    pub fn split(self) -> std::io::Result<(Writer, Reader)> {
        let other = self.stream.try_clone()?;
        Ok((Writer { stream: self.stream, send: self.send, sent: self.sent }, Reader { stream: other, recv: self.recv, received: self.received }))
    }

    pub fn send_json(&mut self, value: &serde_json::Value) -> std::io::Result<()> {
        let mut w = Writer { stream: self.stream.try_clone()?, send: self.send.clone(), sent: self.sent };
        w.send(1, value.to_string().as_bytes())?;
        self.sent = w.sent;
        Ok(())
    }

    pub fn next_json(&mut self) -> std::io::Result<serde_json::Value> {
        let mut r = Reader { stream: self.stream.try_clone()?, recv: self.recv.clone(), received: self.received };
        let (kind, body) = r.next()?;
        self.received = r.received;
        if kind != 1 {
            return Err(bad("expected a message"));
        }
        serde_json::from_slice(&body).map_err(|_| bad("not JSON"))
    }
}

fn exchange(stream: &mut TcpStream, mine: &[u8], theirs: &mut [u8]) -> std::io::Result<()> {
    stream.write_all(mine)?;
    stream.read_exact(theirs)
}

fn fresh() -> std::io::Result<(EphemeralPrivateKey, [u8; 32])> {
    let private = EphemeralPrivateKey::generate(&X25519, &SystemRandom::new()).map_err(|_| bad("key"))?;
    let public = private.compute_public_key().map_err(|_| bad("key"))?;
    Ok((private, public.as_ref().try_into().map_err(|_| bad("key"))?))
}

/// What both hold after saying hello: first byte after the magic says what it's for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wish {
    Pair,
    Link,
}

/// The connecting side says what it wants.
pub fn greet(stream: &mut TcpStream, wish: Wish) -> std::io::Result<()> {
    let mut hello = MAGIC.to_vec();
    hello.push(if wish == Wish::Pair { b'P' } else { b'L' });
    stream.write_all(&hello)
}

pub fn greeted(stream: &mut TcpStream) -> std::io::Result<Wish> {
    let mut hello = [0u8; 5];
    stream.read_exact(&mut hello)?;
    match (&hello[..4] == MAGIC, hello[4]) {
        (true, b'P') => Ok(Wish::Pair),
        (true, b'L') => Ok(Wish::Link),
        _ => Err(bad("not a Peepshow")),
    }
}

/// Pairing, after the greeting: the secret both will keep, the six digits to compare, and the
/// connection to say "yes, the same" over.
pub fn pair(mut stream: TcpStream, started: bool) -> std::io::Result<(Secret, String, Sealed)> {
    let (private, public) = fresh()?;
    let salt: [u8; 32] = random();
    let promise = |public: &[u8], salt: &[u8]| {
        let mut context = digest::Context::new(&digest::SHA256);
        context.update(b"dr-link promise");
        context.update(public);
        context.update(salt);
        context.finish()
    };
    let mut theirs = [0u8; 64];
    if started {
        let mine = promise(&public, &salt);
        exchange(&mut stream, mine.as_ref(), &mut theirs)?;
        stream.write_all(&[&public[..], &salt[..]].concat())?;
    } else {
        let mut promised = [0u8; 32];
        stream.read_exact(&mut promised)?;
        exchange(&mut stream, &[&public[..], &salt[..]].concat(), &mut theirs)?;
        if promise(&theirs[..32], &theirs[32..]).as_ref() != promised {
            return Err(bad("it changed its key"));
        }
    }
    let mine = [&public[..], &salt[..]].concat();
    let (first, second) = if started { (&mine[..], &theirs[..]) } else { (&theirs[..], &mine[..]) };
    let all: [u8; 128] = agree_ephemeral(private, &UnparsedPublicKey::new(&X25519, &theirs[..32]), |shared| derive(shared, b"dr-link pair", &[first, second])).map_err(|_| bad("key"))?;
    let secret: Secret = all[..32].try_into().expect("32");
    let digits = u32::from_be_bytes(all[32..36].try_into().expect("4")) % 1_000_000;
    let (one, two): ([u8; 32], [u8; 32]) = (all[64..96].try_into().expect("32"), all[96..128].try_into().expect("32"));
    let sealed = if started { Sealed::new(stream, &one, &two) } else { Sealed::new(stream, &two, &one) };
    Ok((secret, format!("{:03} {:03}", digits / 1000, digits % 1000), sealed))
}

/// A paired PC connects, after the greeting: `me` is this PC's id; the answer has the other's id,
/// looked up by `secret_of` (None: not paired with it, or not any more).
pub fn link(mut stream: TcpStream, started: bool, me: &[u8; 16], secret_of: impl FnOnce(&[u8; 16]) -> Option<Secret>) -> std::io::Result<([u8; 16], Sealed)> {
    let (private, public) = fresh()?;
    let salt: [u8; 32] = random();
    let mine = [&me[..], &public[..], &salt[..]].concat();
    let mut theirs = [0u8; 80];
    exchange(&mut stream, &mine, &mut theirs)?;
    let id: [u8; 16] = theirs[..16].try_into().expect("16");
    let secret = secret_of(&id).ok_or_else(|| bad("not paired"))?;
    let (first, second) = if started { (&mine[..], &theirs[..]) } else { (&theirs[..], &mine[..]) };
    // Both prove they have the secret, each in its own words.
    let proof = |who: &[u8]| hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &secret), &[b"dr-link proof", who, first, second].concat());
    let (my_part, their_part): (&[u8], &[u8]) = if started { (b"one", b"two") } else { (b"two", b"one") };
    let mut shown = [0u8; 32];
    exchange(&mut stream, proof(my_part).as_ref(), &mut shown)?;
    hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, &secret), &[b"dr-link proof", their_part, first, second].concat(), &shown).map_err(|_| bad("wrong secret"))?;
    let all: [u8; 64] = agree_ephemeral(private, &UnparsedPublicKey::new(&X25519, &theirs[16..48]), |shared| derive(&[shared, &secret[..]].concat(), b"dr-link session", &[first, second])).map_err(|_| bad("key"))?;
    let (one, two): ([u8; 32], [u8; 32]) = (all[..32].try_into().expect("32"), all[32..].try_into().expect("32"));
    Ok((id, if started { Sealed::new(stream, &one, &two) } else { Sealed::new(stream, &two, &one) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Duration;

    fn wire() -> (TcpStream, TcpStream) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(l.local_addr().unwrap()).unwrap();
        let b = l.accept().unwrap().0;
        for s in [&a, &b] {
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        }
        (a, b)
    }

    #[test]
    fn pairing_gives_both_the_same_secret_and_digits() {
        let (mut a, mut b) = wire();
        let other = std::thread::spawn(move || {
            assert_eq!(greeted(&mut b).unwrap(), Wish::Pair);
            let (secret, digits, mut sealed) = pair(b, false).unwrap();
            assert_eq!(sealed.next_json().unwrap()["same"], true);
            sealed.send_json(&serde_json::json!({ "same": true, "name": "Maggie" })).unwrap();
            (secret, digits)
        });
        greet(&mut a, Wish::Pair).unwrap();
        let (secret, digits, mut sealed) = pair(a, true).unwrap();
        sealed.send_json(&serde_json::json!({ "same": true })).unwrap();
        assert_eq!(sealed.next_json().unwrap()["name"], "Maggie");
        let theirs = other.join().unwrap();
        assert_eq!((secret, digits.clone()), theirs);
        assert_eq!(digits.len(), 7);
    }

    #[test]
    fn somebody_in_between_shows_in_the_digits() {
        let ((a, m1), (m2, b)) = (wire(), wire());
        let one = std::thread::spawn(move || pair(a, true).unwrap().1);
        let two = std::thread::spawn(move || pair(b, false).unwrap().1);
        // The one in between pairs with each on its own.
        let x = std::thread::spawn(move || pair(m1, false).unwrap().1);
        let y = std::thread::spawn(move || pair(m2, true).unwrap().1);
        let (one, two) = (one.join().unwrap(), two.join().unwrap());
        assert_eq!(one, x.join().unwrap());
        assert_eq!(two, y.join().unwrap());
        assert_ne!(one, two);
    }

    #[test]
    fn paired_pcs_talk_and_strangers_do_not() {
        let secret: Secret = random();
        let (a, b) = wire();
        let other = std::thread::spawn(move || {
            let (id, sealed) = link(b, false, &[2; 16], |id| (*id == [1; 16]).then_some(secret)).unwrap();
            assert_eq!(id, [1; 16]);
            let (mut w, mut r) = sealed.split().unwrap();
            let (kind, body) = r.next().unwrap();
            w.send(kind, &body).unwrap();
            // Two in a row, in order.
            assert_eq!(r.next().unwrap(), (1, b"second".to_vec()));
        });
        let (id, sealed) = link(a, true, &[1; 16], |_| Some(secret)).unwrap();
        assert_eq!(id, [2; 16]);
        let (mut w, mut r) = sealed.split().unwrap();
        let picture = vec![7u8; 300_000];
        w.send(2, &picture).unwrap();
        w.send(1, b"second").unwrap();
        assert_eq!(r.next().unwrap(), (2, picture));
        other.join().unwrap();

        let (a, b) = wire();
        let other = std::thread::spawn(move || link(b, false, &[2; 16], |_| Some(secret)).is_err());
        assert!(link(a, true, &[1; 16], |_| Some(random())).is_err());
        assert!(other.join().unwrap());
    }

    #[test]
    fn a_changed_message_ends_it() {
        let secret: Secret = random();
        let (a, b) = wire();
        let raw = a.try_clone().unwrap();
        let other = std::thread::spawn(move || {
            let (_, sealed) = link(b, false, &[2; 16], |_| Some(secret)).unwrap();
            let (_w, mut r) = sealed.split().unwrap();
            r.next().is_err()
        });
        let (_, _sealed) = link(a, true, &[1; 16], |_| Some(secret)).unwrap();
        (&raw).write_all(&[&40u32.to_be_bytes()[..], &[9u8; 40]].concat()).unwrap();
        assert!(other.join().unwrap());
    }
}
