//! EVE settings files (`core_user_*.dat`, `core_char_*.dat`) read without losing a byte, so one
//! value can be changed and the file written back exactly as EVE wrote it otherwise (20 Nov).
//!
//! `blue.rs` reads these files into plain values for showing and comparing; that's lossy (the
//! same number can be stored several ways). Here every value keeps its own opcode byte, its
//! length bytes and its payload, so `write(parse(file)) == file` byte for byte. This is the
//! ground under seats and templates (client-setup-plan.md: "Writing .dat files: re-serialise
//! and check the result reads back identically before any value edits").
//!
//! Nothing here touches a file on disk: it turns bytes into a tree and a tree into bytes.

/// A whole settings file: the value tree and the shared-object slot table at the end.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub root: Node,
    pub tail: Vec<u32>,
}

/// One value as stored: opcode byte (0x40 = "also kept as a shared object"), its length
/// bytes as written, and what follows.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub op: u8,
    pub head: Vec<u8>,
    pub body: Body,
    /// 7 Dec: the shared object's slot number (from the file's slot table), when `op` has 0x40.
    pub slot: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// Bytes after the opcode and length: numbers, text, a REF's slot (in `head`).
    Raw(Vec<u8>),
    /// Tuples, lists and two-part objects.
    Items(Vec<Node>),
    /// Dicts, in file order; each entry is stored value first, then key.
    Dict(Vec<(Node, Node)>),
    /// Objects 0x22 / 0x23: parts up to the first 0x2d, then key/value parts up to the second.
    Ext(Vec<Node>, Vec<Node>),
}

const MAX_DEPTH: usize = 200;
const MARK: u8 = 0x2d;

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    end: usize,
    shared: usize,
    tail: Vec<u32>,
}

impl<'a> Parser<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.at + n > self.end {
            return Err(format!("ran past the end at byte {}", self.at));
        }
        let out = &self.bytes[self.at..self.at + n];
        self.at += n;
        Ok(out)
    }

    fn byte(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    fn peek(&self) -> Result<u8, String> {
        if self.at < self.end { Ok(self.bytes[self.at]) } else { Err("ran past the end".into()) }
    }

    /// A length as written (one byte, or 0xff and four) and its value.
    fn size(&mut self) -> Result<(Vec<u8>, usize), String> {
        let n = self.byte()?;
        if n == 0xff {
            let b = self.take(4)?;
            let mut head = vec![0xff];
            head.extend_from_slice(b);
            return Ok((head, u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize));
        }
        Ok((vec![n], n as usize))
    }

    fn items(&mut self, n: usize, depth: usize) -> Result<Vec<Node>, String> {
        let mut out = Vec::with_capacity(n.min(4096));
        for _ in 0..n {
            out.push(self.node(depth + 1)?);
        }
        Ok(out)
    }

    fn node(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH {
            return Err("nested too deep".into());
        }
        let at = self.at;
        let op = self.byte()?;
        if op & 0x80 != 0 {
            return Err(format!("unknown opcode {op:#04x} at byte {at}"));
        }
        let raw = |p: &mut Self, n: usize| -> Result<Body, String> { Ok(Body::Raw(p.take(n)?.to_vec())) };
        let (head, body) = match op & 0x3f {
            0x01 | 0x07 | 0x08 | 0x09 | 0x0b | 0x0e | 0x28 | 0x1f | 0x20 | 0x24 | 0x26 => (vec![], Body::Raw(vec![])),
            0x03 | 0x0a => (vec![], raw(self, 8)?),
            0x04 => (vec![], raw(self, 4)?),
            0x05 | 0x29 => (vec![], raw(self, 2)?),
            0x06 | 0x0f | 0x11 => (vec![], raw(self, 1)?),
            0x02 | 0x10 | 0x13 | 0x2e => {
                let (head, n) = self.size()?;
                (head, raw(self, n)?)
            }
            0x12 => {
                let (head, n) = self.size()?;
                (head, raw(self, n.checked_mul(2).ok_or("bad length")?)?)
            }
            0x2f => {
                let n = self.byte()?;
                (vec![n], raw(self, n as usize)?)
            }
            0x1b => {
                let (head, _) = self.size()?;
                (head, Body::Raw(vec![]))
            }
            0x14 | 0x15 => {
                let (head, n) = self.size()?;
                (head, Body::Items(self.items(n, depth)?))
            }
            0x25 | 0x27 => (vec![], Body::Items(self.items(1, depth)?)),
            0x2c | 0x17 => (vec![], Body::Items(self.items(2, depth)?)),
            0x16 => {
                let (head, n) = self.size()?;
                let mut entries = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    let value = self.node(depth + 1)?;
                    let key = self.node(depth + 1)?;
                    entries.push((value, key));
                }
                (head, Body::Dict(entries))
            }
            0x22 | 0x23 => {
                let mut first = vec![self.node(depth + 1)?];
                while self.peek()? != MARK {
                    first.push(self.node(depth + 1)?);
                }
                self.at += 1;
                let mut pairs = Vec::new();
                while self.peek()? != MARK {
                    pairs.push(self.node(depth + 1)?);
                    pairs.push(self.node(depth + 1)?);
                }
                self.at += 1;
                (vec![], Body::Ext(first, pairs))
            }
            other => return Err(format!("unknown opcode {other:#04x} at byte {at}")),
        };
        // A shared object takes its slot once it has been read (inner ones first), as EVE's
        // reader numbers them; the file's slot table lists them in that order.
        let slot = if op & 0x40 != 0 {
            let slot = *self.tail.get(self.shared).ok_or("more shared objects than the file says")?;
            self.shared += 1;
            Some(slot)
        } else {
            None
        };
        Ok(Node { op, head, body, slot })
    }
}

/// Read a whole file, keeping every byte. Fails (never panics) on anything it doesn't know.
pub fn parse(bytes: &[u8]) -> Result<File, String> {
    if bytes.len() < 6 || bytes[0] != 0x7e {
        return Err("not an EVE settings file".into());
    }
    let count = u32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]) as usize;
    let tail_len = count.checked_mul(4).ok_or("bad shared count")?;
    if tail_len + 5 > bytes.len() {
        return Err("bad shared count".into());
    }
    let end = bytes.len() - tail_len;
    let tail: Vec<u32> = bytes[end..].chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
    let mut parser = Parser { bytes, at: 5, end, shared: 0, tail: tail.clone() };
    let root = parser.node(0)?;
    if parser.at != end {
        return Err(format!("{} bytes left over", end - parser.at));
    }
    if parser.shared != count {
        return Err(format!("found {} shared objects, the file says {count}", parser.shared));
    }
    Ok(File { root, tail })
}

impl File {
    /// The file's bytes again (identical to what was parsed, unless something was changed).
    /// 7 Dec: the slot table comes from the tree (in the order EVE reads them back), so it
    /// stays right after values are added, removed or copied in.
    ///
    /// 8 Dec (Test02 on nightbird): EVE numbers its shared objects 1..count with no gaps, and
    /// a file with gaps (an edit took some shared objects out) made EVE throw the whole file
    /// away and start the character from defaults. So the slots are numbered again, 1..count
    /// in their old order, and every pointer follows; a file nobody changed comes out the same.
    pub fn write(&self) -> Vec<u8> {
        let mut slots: Vec<u32> = Vec::new();
        self.root.each_post(&mut |n| {
            if let (true, Some(slot)) = (n.is_shared(), n.slot) {
                slots.push(slot);
            }
        });
        slots.sort_unstable();
        slots.dedup();
        let renumber: std::collections::HashMap<u32, u32> = slots.iter().enumerate().map(|(i, s)| (*s, i as u32 + 1)).collect();
        let mut body = Vec::new();
        let mut tail = Vec::new();
        self.root.write_to(&mut body, &mut tail, Some(&renumber));
        let mut out = vec![0x7e];
        out.extend((tail.len() as u32).to_le_bytes());
        out.extend(body);
        for slot in &tail {
            out.extend(slot.to_le_bytes());
        }
        out
    }
}

impl Node {
    /// `renumber`: old slot -> new slot, for the shared objects and the pointers at them.
    fn write_to(&self, out: &mut Vec<u8>, tail: &mut Vec<u32>, renumber: Option<&std::collections::HashMap<u32, u32>>) {
        let shared = self.is_shared() && self.slot.is_some();
        out.push(if shared { self.op | 0x40 } else { self.op & !0x40 });
        match (self.ref_slot(), renumber) {
            (Some(slot), Some(map)) => out.extend(size_head(*map.get(&slot).unwrap_or(&slot) as usize)),
            _ => out.extend(&self.head),
        }
        match &self.body {
            Body::Raw(bytes) => out.extend(bytes),
            Body::Items(items) => items.iter().for_each(|n| n.write_to(out, tail, renumber)),
            Body::Dict(entries) => {
                for (value, key) in entries {
                    value.write_to(out, tail, renumber);
                    key.write_to(out, tail, renumber);
                }
            }
            Body::Ext(first, pairs) => {
                first.iter().for_each(|n| n.write_to(out, tail, renumber));
                out.push(MARK);
                pairs.iter().for_each(|n| n.write_to(out, tail, renumber));
                out.push(MARK);
            }
        }
        if shared {
            let slot = self.slot.expect("checked");
            tail.push(renumber.and_then(|m| m.get(&slot).copied()).unwrap_or(slot));
        }
    }

    /// Whether this value is also kept as a shared object (others may point at it).
    pub fn is_shared(&self) -> bool {
        self.op & 0x40 != 0
    }

    /// Whether this value or anything inside it is shared (changing it would change what
    /// other places pointing at it see, or renumber the slots).
    pub fn holds_shared(&self) -> bool {
        self.is_shared()
            || match &self.body {
                Body::Raw(_) => false,
                Body::Items(items) => items.iter().any(Node::holds_shared),
                Body::Dict(entries) => entries.iter().any(|(v, k)| v.holds_shared() || k.holds_shared()),
                Body::Ext(a, b) => a.iter().chain(b).any(Node::holds_shared),
            }
    }

    /// Whether this is a REF to a shared object.
    pub fn is_ref(&self) -> bool {
        self.op & 0x3f == 0x1b
    }

    /// A key's text (plain, wide or single-character strings), when it is one.
    pub fn text(&self) -> Option<String> {
        let Body::Raw(bytes) = &self.body else { return None };
        match self.op & 0x3f {
            0x10 | 0x13 | 0x2e | 0x0f => Some(String::from_utf8_lossy(bytes).into_owned()),
            0x0e | 0x28 => Some(String::new()),
            0x12 | 0x29 => Some(String::from_utf16_lossy(&bytes.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())),
            _ => None,
        }
    }

    /// Text, or the name of a Python thing (0x02).
    pub fn text_lossy(&self) -> Option<String> {
        match &self.body {
            Body::Raw(bytes) if self.op & 0x3f == 0x02 => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => self.text(),
        }
    }

    /// A dict's own count, after entries were taken out of its body.
    pub fn set_dict_size(&mut self, n: usize) {
        self.head = size_head(n);
    }

    /// The entry under a text key of a dict (the first; keys stored as REFs aren't followed).
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Node> {
        let Body::Dict(entries) = &mut self.body else { return None };
        entries.iter_mut().find(|(_, k)| k.text().as_deref() == Some(key)).map(|(v, _)| v)
    }

    pub fn get(&self, key: &str) -> Option<&Node> {
        let Body::Dict(entries) = &self.body else { return None };
        entries.iter().find(|(_, k)| k.text().as_deref() == Some(key)).map(|(v, _)| v)
    }

    /// Follow a path of text keys through dicts.
    pub fn at_mut(&mut self, path: &[&str]) -> Option<&mut Node> {
        path.iter().try_fold(self, |node, key| node.get_mut(key))
    }

    /// The (file time, value) pair EVE stores most settings as: the value part.
    pub fn stamped_value_mut(&mut self) -> Option<&mut Node> {
        let kind = self.op & 0x3f;
        match &mut self.body {
            Body::Items(pair) if matches!(kind, 0x2c | 0x14) && pair.len() == 2 => pair.get_mut(1),
            _ => None,
        }
    }

    /// A number, as EVE writes the smallest form (never shared).
    pub fn int(value: i64) -> Node {
        let (op, raw) = match value {
            -1 => (0x07, vec![]),
            0 => (0x08, vec![]),
            1 => (0x09, vec![]),
            v if i8::try_from(v).is_ok() => (0x06, (v as i8).to_le_bytes().to_vec()),
            v if i16::try_from(v).is_ok() => (0x05, (v as i16).to_le_bytes().to_vec()),
            v if i32::try_from(v).is_ok() => (0x04, (v as i32).to_le_bytes().to_vec()),
            v => (0x03, v.to_le_bytes().to_vec()),
        };
        Node { op, head: vec![], body: Body::Raw(raw), slot: None }
    }

    pub fn float(value: f64) -> Node {
        if value == 0.0 {
            Node { op: 0x0b, head: vec![], body: Body::Raw(vec![]), slot: None }
        } else {
            Node { op: 0x0a, head: vec![], body: Body::Raw(value.to_le_bytes().to_vec()), slot: None }
        }
    }

    pub fn bool(value: bool) -> Node {
        Node { op: if value { 0x1f } else { 0x20 }, head: vec![], body: Body::Raw(vec![]), slot: None }
    }
}

/// Change one value inside a file without touching anything else. Refuses when the old or the
/// new value is (or holds) a shared object, since other places may point at it.
pub fn replace(file: &mut File, path: &[&str], new: Node) -> Result<(), String> {
    if new.holds_shared() {
        return Err("the new value can't be a shared object".into());
    }
    let node = file.root.at_mut(path).ok_or_else(|| format!("no {} in this file", path.join(" → ")))?;
    let stamped = node.stamped_value_mut().is_some();
    let target = if stamped { node.stamped_value_mut().expect("checked") } else { node };
    if target.holds_shared() || target.is_ref() {
        return Err(format!("{} is shared with other settings; not changed", path.join(" → ")));
    }
    *target = new;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// 7 Dec (Tsa: "build that profile reader/writer"): edits that change the file's shape: add,
// replace or remove dict entries anywhere, and copy values in from another file. Shared objects
// stay right: a value that others point at is never changed under them (the edited place gets
// its own copy), and when a shared object is removed, the first place still pointing at it gets
// a copy of it, so every pointer still points back at something. Checked by writing, reading
// back and comparing every value (tests below, and 722 random edits on 31 of Tsa's files).
// ---------------------------------------------------------------------------------------------

/// One step of a path: a dict key, matched by its value (text, number, or anything else).
#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Text(String),
    Int(i64),
    /// Any other key (tuples like `('myPlaces', 'localLocations')`), as a plain value.
    Value(Value),
}

impl From<&str> for Key {
    fn from(s: &str) -> Self {
        Key::Text(s.to_string())
    }
}

impl From<i64> for Key {
    fn from(n: i64) -> Self {
        Key::Int(n)
    }
}

/// A value with every pointer followed, for comparing and for making new nodes.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    None,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Tuple(Vec<Value>),
    List(Vec<Value>),
    Dict(Vec<(Value, Value)>),
    /// Objects, classes and anything else: kept as bytes of the written node, only compared.
    Other(Vec<u8>),
}

impl Key {
    fn matches(&self, v: &Value) -> bool {
        match (self, v) {
            (Key::Text(a), Value::Text(b)) => a == b,
            (Key::Int(a), Value::Int(b)) => a == b,
            (Key::Value(a), b) => a == b,
            _ => false,
        }
    }

    fn value(&self) -> Value {
        match self {
            Key::Text(s) => Value::Text(s.clone()),
            Key::Int(n) => Value::Int(*n),
            Key::Value(v) => v.clone(),
        }
    }
}

/// The shared objects of a file by slot (the first one written with each slot).
pub type Shared = std::collections::HashMap<u32, Node>;

impl File {
    pub fn shared(&self) -> Shared {
        let mut out = Shared::new();
        self.root.each_post(&mut |n| {
            if let (true, Some(slot)) = (n.is_shared(), n.slot) {
                out.entry(slot).or_insert_with(|| n.clone());
            }
        });
        out
    }

    /// The value at a path, pointers followed.
    pub fn value_at(&self, path: &[Key]) -> Option<Value> {
        let shared = self.shared();
        let mut node = &self.root;
        for key in path {
            let node_now = node.follow(&shared)?;
            node = node_now.entry_of(key, &shared).map(|i| &node_now.entries()[i].0)?;
        }
        Some(node.value(&shared))
    }

    /// Put a value at a path (replacing what's there or adding the entry). The dicts on the
    /// way must exist.
    pub fn put(&mut self, path: &[Key], new: Node) -> Result<(), String> {
        let (last, parents) = path.split_last().ok_or("empty path")?;
        let before = self.shared();
        let new = new.detached(&before);
        let dict = self.root.private_path(parents, &before)?;
        match dict.entry_of(last, &before) {
            Some(i) => dict.entries_mut()[i].0 = new,
            None => dict.push_entry(Node::from_value(&last.value())?, new)?,
        }
        heal(&mut self.root, &before);
        Ok(())
    }

    /// Remove the entry at a path. False when it wasn't there.
    pub fn remove(&mut self, path: &[Key]) -> Result<bool, String> {
        let (last, parents) = path.split_last().ok_or("empty path")?;
        let before = self.shared();
        let dict = match self.root.private_path(parents, &before) {
            Ok(d) => d,
            Err(_) => return Ok(false),
        };
        let Some(i) = dict.entry_of(last, &before) else { return Ok(false) };
        dict.remove_entry(i)?;
        heal(&mut self.root, &before);
        Ok(true)
    }

    /// A value from this file at a path, ready to put into another file (pointers resolved).
    pub fn take_out(&self, path: &[Key]) -> Option<Node> {
        let shared = self.shared();
        let mut node = &self.root;
        for key in path {
            let node_now = node.follow(&shared)?;
            node = node_now.entry_of(key, &shared).map(|i| &node_now.entries()[i].0)?;
        }
        Some(node.detached(&shared))
    }
}

/// 1 Jan: many entries of one section at once (parts.rs), with one tidy-up at the end.
impl File {
    /// Every entry of a section whose key `want` says yes to: (key, value) ready for another file.
    pub fn take_many(&self, section: &str, want: &dyn Fn(&Value) -> bool) -> Vec<(Node, Node)> {
        let shared = self.shared();
        let Some(dict) = self.root.entry_of(&section.into(), &shared).and_then(|i| self.root.entries()[i].0.follow(&shared)) else { return Vec::new() };
        dict.entries().iter().filter(|(_, k)| want(&k.value(&shared))).map(|(v, k)| (k.detached(&shared), v.detached(&shared))).collect()
    }

    /// A section's entries `drop` says yes to become exactly `new` (same keys keep their place).
    pub fn set_many(&mut self, section: &str, drop: &dyn Fn(&Value) -> bool, new: Vec<(Node, Node)>) -> Result<(), String> {
        let before = self.shared();
        if self.root.entry_of(&section.into(), &before).is_none() {
            if new.is_empty() {
                return Ok(());
            }
            self.root.push_entry(Node::from_value(&Value::Text(section.into()))?, Node::from_value(&Value::Dict(vec![]))?)?;
        }
        let dict = self.root.private_path(&[section.into()], &before)?;
        let mut new: Vec<(Value, Node, Option<Node>)> = new.into_iter().map(|(k, v)| (k.value(&before), k.detached(&before), Some(v.detached(&before)))).collect();
        let entries = std::mem::take(dict.entries_mut());
        for (v, k) in entries {
            let key = k.value(&before);
            if let Some(n) = new.iter_mut().find(|n| n.0 == key && n.2.is_some()) {
                dict.entries_mut().push((n.2.take().expect("checked"), k));
            } else if !drop(&key) {
                dict.entries_mut().push((v, k));
            }
        }
        for (_, k, v) in new {
            if let Some(v) = v {
                dict.entries_mut().push((v, k));
            }
        }
        dict.head = size_head(dict.entries().len());
        heal(&mut self.root, &before);
        Ok(())
    }

    /// An empty settings file (only to carry parts in).
    pub fn empty() -> File {
        File { root: Node { op: 0x16, head: vec![0], body: Body::Dict(vec![]), slot: None }, tail: vec![] }
    }
}

impl Node {
    fn plain(op: u8, head: Vec<u8>, body: Body) -> Node {
        Node { op, head, body, slot: None }
    }

    /// A REF's slot number.
    pub fn ref_slot(&self) -> Option<u32> {
        if !self.is_ref() {
            return None;
        }
        match self.head.as_slice() {
            [0xff, a, b, c, d] => Some(u32::from_le_bytes([*a, *b, *c, *d])),
            [n] => Some(*n as u32),
            _ => None,
        }
    }

    fn ref_to(slot: u32) -> Node {
        Node::plain(0x1b, size_head(slot as usize), Body::Raw(vec![]))
    }

    /// What this points at (itself when it isn't a pointer).
    fn follow<'a>(&'a self, shared: &'a Shared) -> Option<&'a Node> {
        match self.ref_slot() {
            Some(slot) => shared.get(&slot),
            None => Some(self),
        }
    }

    fn entries(&self) -> &[(Node, Node)] {
        match &self.body {
            Body::Dict(e) => e,
            _ => &[],
        }
    }

    fn entries_mut(&mut self) -> &mut Vec<(Node, Node)> {
        match &mut self.body {
            Body::Dict(e) => e,
            _ => unreachable!("only called on dicts"),
        }
    }

    fn entry_of(&self, key: &Key, shared: &Shared) -> Option<usize> {
        self.entries().iter().position(|(_, k)| key.matches(&k.value(shared)))
    }

    fn push_entry(&mut self, key: Node, value: Node) -> Result<(), String> {
        let Body::Dict(entries) = &mut self.body else { return Err("not a dict".into()) };
        entries.push((value, key));
        self.head = size_head(entries.len());
        Ok(())
    }

    fn remove_entry(&mut self, i: usize) -> Result<(), String> {
        let Body::Dict(entries) = &mut self.body else { return Err("not a dict".into()) };
        entries.remove(i);
        self.head = size_head(entries.len());
        Ok(())
    }

    /// Walk to the dict at a path, giving every value on the way its own copy when other places
    /// point at it (they keep seeing the old one).
    fn private_path(&mut self, path: &[Key], before: &Shared) -> Result<&mut Node, String> {
        let mut node = self;
        node.make_private(before);
        for key in path {
            let i = node.entry_of(key, before).ok_or_else(|| format!("no {key:?} here"))?;
            node = &mut node.entries_mut()[i].0;
            node.make_private(before);
        }
        if !matches!(node.body, Body::Dict(_)) {
            return Err("not a dict".into());
        }
        Ok(node)
    }

    fn make_private(&mut self, before: &Shared) {
        if let Some(slot) = self.ref_slot() {
            if let Some(target) = before.get(&slot) {
                *self = target.clone();
            }
        }
        // Others pointing at it get the old one back (heal copies it to the first of them).
        self.unshare();
    }

    fn unshare(&mut self) {
        self.op &= !0x40;
        self.slot = None;
    }

    /// A copy with every pointer replaced by what it points at and nothing shared: safe to put
    /// anywhere, in this file or another.
    pub fn detached(&self, shared: &Shared) -> Node {
        if let Some(target) = self.ref_slot().and_then(|s| shared.get(&s)) {
            return target.detached(shared);
        }
        let mut out = self.clone();
        out.unshare();
        out.body = match &self.body {
            Body::Raw(b) => Body::Raw(b.clone()),
            Body::Items(items) => Body::Items(items.iter().map(|n| n.detached(shared)).collect()),
            Body::Dict(e) => Body::Dict(e.iter().map(|(v, k)| (v.detached(shared), k.detached(shared))).collect()),
            Body::Ext(a, b) => Body::Ext(a.iter().map(|n| n.detached(shared)).collect(), b.iter().map(|n| n.detached(shared)).collect()),
        };
        out
    }

    fn each_post(&self, f: &mut dyn FnMut(&Node)) {
        match &self.body {
            Body::Raw(_) => {}
            Body::Items(items) => items.iter().for_each(|n| n.each_post(f)),
            Body::Dict(e) => e.iter().for_each(|(v, k)| {
                v.each_post(f);
                k.each_post(f);
            }),
            Body::Ext(a, b) => a.iter().chain(b).for_each(|n| n.each_post(f)),
        }
        f(self);
    }

    fn kids_mut(&mut self) -> Vec<&mut Node> {
        match &mut self.body {
            Body::Raw(_) => vec![],
            Body::Items(items) => items.iter_mut().collect(),
            Body::Dict(e) => e.iter_mut().flat_map(|(v, k)| [v, k]).collect(),
            Body::Ext(a, b) => a.iter_mut().chain(b.iter_mut()).collect(),
        }
    }

    /// The plain value, pointers followed.
    pub fn value(&self, shared: &Shared) -> Value {
        if let Some(slot) = self.ref_slot() {
            return shared.get(&slot).map_or(Value::None, |n| n.value(shared));
        }
        let raw = match &self.body {
            Body::Raw(b) => b.as_slice(),
            _ => &[],
        };
        let int = |b: &[u8]| {
            let mut buf = [if b.last().is_some_and(|x| x & 0x80 != 0) { 0xff } else { 0 }; 8];
            buf[..b.len().min(8)].copy_from_slice(&b[..b.len().min(8)]);
            i64::from_le_bytes(buf)
        };
        let items = |s: &Self| match &s.body {
            Body::Items(i) => i.iter().map(|n| n.value(shared)).collect(),
            _ => vec![],
        };
        match self.op & 0x3f {
            0x01 => Value::None,
            0x03 | 0x04 | 0x05 | 0x06 => Value::Int(int(raw)),
            0x2f if raw.len() <= 8 => Value::Int(int(raw)),
            0x07 => Value::Int(-1),
            0x08 => Value::Int(0),
            0x09 => Value::Int(1),
            0x0a => Value::Float(f64::from_le_bytes(raw.try_into().unwrap_or([0; 8]))),
            0x0b => Value::Float(0.0),
            0x1f => Value::Bool(true),
            0x20 => Value::Bool(false),
            0x0e | 0x28 | 0x0f | 0x10 | 0x13 | 0x2e | 0x12 | 0x29 => Value::Text(self.text().unwrap_or_default()),
            0x14 | 0x24 | 0x25 | 0x2c => Value::Tuple(items(self)),
            0x15 | 0x26 | 0x27 => Value::List(items(self)),
            0x16 => Value::Dict(self.entries().iter().map(|(v, k)| (k.value(shared), v.value(shared))).collect()),
            _ => {
                let mut out = Vec::new();
                self.detached(shared).write_to(&mut out, &mut Vec::new(), None);
                Value::Other(out)
            }
        }
    }

    /// A new node for a plain value, in the forms EVE itself writes.
    pub fn from_value(v: &Value) -> Result<Node, String> {
        let many = |items: &[Value]| items.iter().map(Node::from_value).collect::<Result<Vec<_>, _>>();
        Ok(match v {
            Value::None => Node::plain(0x01, vec![], Body::Raw(vec![])),
            Value::Bool(b) => Node::bool(*b),
            Value::Int(n) => Node::int(*n),
            Value::Float(f) => Node::float(*f),
            Value::Text(s) if s.is_empty() => Node::plain(0x28, vec![], Body::Raw(vec![])),
            Value::Text(s) if s.is_ascii() => Node::plain(0x13, size_head(s.len()), Body::Raw(s.as_bytes().to_vec())),
            Value::Text(s) => {
                let units: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
                Node::plain(0x12, size_head(units.len() / 2), Body::Raw(units))
            }
            Value::Tuple(items) => match items.len() {
                0 => Node::plain(0x24, vec![], Body::Raw(vec![])),
                1 => Node::plain(0x25, vec![], Body::Items(many(items)?)),
                2 => Node::plain(0x2c, vec![], Body::Items(many(items)?)),
                n => Node::plain(0x14, size_head(n), Body::Items(many(items)?)),
            },
            Value::List(items) => match items.len() {
                0 => Node::plain(0x26, vec![], Body::Raw(vec![])),
                1 => Node::plain(0x27, vec![], Body::Items(many(items)?)),
                n => Node::plain(0x15, size_head(n), Body::Items(many(items)?)),
            },
            Value::Dict(entries) => {
                let body = entries.iter().map(|(k, v)| Ok((Node::from_value(v)?, Node::from_value(k)?))).collect::<Result<Vec<_>, String>>()?;
                Node::plain(0x16, size_head(body.len()), Body::Dict(body))
            }
            Value::Other(bytes) => {
                let mut file = vec![0x7e, 0, 0, 0, 0];
                file.extend(bytes);
                parse(&file)?.root
            }
        })
    }

    /// EVE's usual (file time, value) pair.
    pub fn stamped(file_time: i64, value: Node) -> Node {
        let time = Node::plain(0x2f, vec![8], Body::Raw(file_time.to_le_bytes().to_vec()));
        Node::plain(0x2c, vec![], Body::Items(vec![time, value]))
    }
}

/// A length as EVE writes it: one byte, or 0xff and four.
fn size_head(n: usize) -> Vec<u8> {
    if n < 0xff {
        vec![n as u8]
    } else {
        let mut h = vec![0xff];
        h.extend((n as u32).to_le_bytes());
        h
    }
}

/// After an edit: in file order, a pointer whose shared object is no longer written before it
/// gets a copy of that object in its place (later ones point at that copy again), and a second
/// object with an already-used slot is made plain.
fn heal(root: &mut Node, before: &Shared) {
    let mut seen = std::collections::HashSet::new();
    heal_in(root, before, &mut seen);
}

fn heal_in(node: &mut Node, before: &Shared, seen: &mut std::collections::HashSet<u32>) {
    for kid in node.kids_mut() {
        if let Some(slot) = kid.ref_slot() {
            if seen.contains(&slot) {
                continue;
            }
            if let Some(target) = before.get(&slot) {
                *kid = target.clone();
                refs_for_seen(kid, seen);
            }
        }
        heal_in(kid, before, seen);
    }
    if let (true, Some(slot)) = (node.is_shared(), node.slot) {
        if !seen.insert(slot) {
            node.unshare();
        }
    }
}

/// Inside a copied-in object, objects already written earlier become pointers to them again.
fn refs_for_seen(node: &mut Node, seen: &std::collections::HashSet<u32>) {
    for kid in node.kids_mut() {
        match kid.slot {
            Some(slot) if kid.is_shared() && seen.contains(&slot) => *kid = Node::ref_to(slot),
            _ => refs_for_seen(kid, seen),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// header (1 shared), dict of 2: ("audio": (stamp, 0.5)), ("ui": {"turretsEnabled": (stamp, 1), "audio": True by REF}).
    fn sample() -> Vec<u8> {
        let stamp = 134_394_328_018_117_906i64.to_le_bytes();
        let mut b = vec![0x7e, 1, 0, 0, 0];
        b.extend([0x16, 2]);
        b.extend([0x2c, 0x2f, 8]);
        b.extend(stamp);
        b.push(0x0a);
        b.extend(0.5f64.to_le_bytes());
        b.extend([0x13 | 0x40, 5]);
        b.extend(b"audio");
        b.extend([0x16, 2]);
        b.extend([0x2c, 0x2f, 8]);
        b.extend(stamp);
        b.push(0x09);
        b.extend([0x13, 14]);
        b.extend(b"turretsEnabled");
        b.push(0x1f);
        b.extend([0x1b, 1]);
        b.extend([0x13, 2]);
        b.extend(b"ui");
        b.extend(1u32.to_le_bytes());
        b
    }

    #[test]
    fn writes_back_byte_for_byte() {
        let bytes = sample();
        assert_eq!(parse(&bytes).unwrap().write(), bytes);
    }

    #[test]
    fn changes_one_stamped_value_and_keeps_the_rest() {
        let bytes = sample();
        let mut file = parse(&bytes).unwrap();
        replace(&mut file, &["ui", "turretsEnabled"], Node::int(0)).unwrap();
        let out = file.write();
        assert_eq!(out.len(), bytes.len());
        assert_eq!(out.iter().zip(&bytes).filter(|(a, b)| a != b).count(), 1);
        // A value stored under a shared key is still its own value.
        assert!(replace(&mut file, &["audio"], Node::float(0.7)).is_ok());
        assert!(replace(&mut file, &["nope"], Node::int(3)).is_err());
    }

    #[test]
    fn refuses_to_touch_shared_values() {
        let mut file = parse(&sample()).unwrap();
        // ui → audio is a REF to the shared "audio" key.
        assert!(replace(&mut file, &["ui", "audio"], Node::bool(false)).is_err());
        let shared = Node { op: 0x09 | 0x40, head: vec![], body: Body::Raw(vec![]), slot: Some(9) };
        assert!(replace(&mut file, &["ui", "turretsEnabled"], shared).is_err());
    }

    #[test]
    fn numbers_take_evess_smallest_form() {
        for (v, op) in [(-1, 0x07), (0, 0x08), (1, 0x09), (100, 0x06), (-300, 0x05), (70_000, 0x04), (1 << 40, 0x03)] {
            assert_eq!(Node::int(v).op, op, "{v}");
        }
    }

    #[test]
    fn broken_files_fail_without_panicking() {
        let good = sample();
        for cut in 0..good.len() {
            let _ = parse(&good[..cut]);
        }
        assert!(parse(b"nope").is_err());
    }

    // ---- 7 Dec: shape-changing edits ----

    fn reread(file: &File) -> File {
        parse(&file.write()).expect("reads back")
    }

    #[test]
    fn removing_a_shared_object_gives_its_pointer_a_copy() {
        let mut file = parse(&sample()).unwrap();
        // The top-level "audio" key is the shared object ui → "audio" points at.
        assert!(file.remove(&["audio".into()]).unwrap());
        let back = reread(&file);
        assert_eq!(back.value_at(&["ui".into(), "audio".into()]), Some(Value::Bool(true)));
        assert_eq!(back.value_at(&["audio".into()]), None);
        assert!(!back.write().is_empty());
        // The copy keeps the slot (nothing else points at it now; harmless, EVE reads it the same).
        assert_eq!(parse(&back.write()).unwrap().shared().len(), 1);
    }

    #[test]
    fn shared_objects_are_numbered_without_gaps_after_an_edit() {
        // { "a": "x" (shared, slot 1), "b": "y" (shared, slot 2), "c": -> slot 2 }
        let mut b = vec![0x7e, 2, 0, 0, 0, 0x16, 3];
        b.extend([0x13 | 0x40, 1, b'x', 0x13, 1, b'a']);
        b.extend([0x13 | 0x40, 1, b'y', 0x13, 1, b'b']);
        b.extend([0x1b, 2, 0x13, 1, b'c']);
        b.extend(1u32.to_le_bytes());
        b.extend(2u32.to_le_bytes());
        let mut file = parse(&b).unwrap();
        assert_eq!(file.write(), b, "an untouched file comes out the same");
        assert!(file.remove(&["a".into()]).unwrap());
        let out = file.write();
        let back = parse(&out).unwrap();
        // EVE resets a file whose slots aren't exactly 1..count (Test02, 8 Dec).
        assert_eq!(back.tail, vec![1]);
        assert_eq!(back.value_at(&["c".into()]), Some(Value::Text("y".into())));
        assert_eq!(back.value_at(&["b".into()]), Some(Value::Text("y".into())));
    }

    #[test]
    fn put_adds_and_replaces_entries_and_keeps_everything_else() {
        let mut file = parse(&sample()).unwrap();
        file.put(&["ui".into(), "brightness".into()], Node::stamped(134_394_328_018_117_906, Node::float(1.25))).unwrap();
        file.put(&["ui".into(), "turretsEnabled".into()], Node::int(0)).unwrap();
        file.put(&[Key::Int(1049600335879)], Node::from_value(&Value::List((11..=18).map(Value::Int).collect())).unwrap()).unwrap();
        let back = reread(&file);
        assert_eq!(back.value_at(&["ui".into(), "turretsEnabled".into()]), Some(Value::Int(0)));
        assert_eq!(back.value_at(&["ui".into(), "audio".into()]), Some(Value::Bool(true)));
        assert!(matches!(back.value_at(&["ui".into(), "brightness".into()]), Some(Value::Tuple(t)) if t[1] == Value::Float(1.25)));
        assert_eq!(back.value_at(&[Key::Int(1049600335879)]).map(|v| matches!(v, Value::List(l) if l.len() == 8)), Some(true));
        assert!(matches!(back.value_at(&["audio".into()]), Some(Value::Tuple(_))));
        // Nothing to remove / no such dict on the way.
        assert!(!file.remove(&["nope".into()]).unwrap());
        assert!(file.put(&["nope".into(), "x".into()], Node::int(1)).is_err());
    }

    #[test]
    fn editing_under_a_shared_key_leaves_the_others_alone() {
        // ui's "audio" key points at the shared "audio"; replacing ui → audio mustn't change it.
        let mut file = parse(&sample()).unwrap();
        file.put(&["ui".into(), "audio".into()], Node::bool(false)).unwrap();
        let back = reread(&file);
        assert_eq!(back.value_at(&["ui".into(), "audio".into()]), Some(Value::Bool(false)));
        assert!(matches!(back.value_at(&["audio".into()]), Some(Value::Tuple(_))));
    }

    #[test]
    fn values_copy_from_one_file_into_another() {
        let from = parse(&sample()).unwrap();
        let mut to = parse(&sample()).unwrap();
        to.remove(&["ui".into()]).unwrap();
        let ui = from.take_out(&["ui".into()]).unwrap();
        to.put(&["copied".into()], ui).unwrap();
        let back = reread(&to);
        assert_eq!(back.value_at(&["copied".into(), "audio".into()]), Some(Value::Bool(true)));
        assert_eq!(back.value_at(&["copied".into()]), from.value_at(&["ui".into()]));
    }

    #[test]
    fn plain_values_round_trip_through_nodes() {
        let v = Value::Dict(vec![
            (Value::Text("a".into()), Value::Tuple(vec![Value::Int(70_000), Value::Float(0.5)])),
            (Value::Tuple(vec![Value::Text("myPlaces".into()), Value::Text("localLocations".into())]), Value::List(vec![Value::Bool(true), Value::None])),
            (Value::Int(3), Value::Text("Ünï".into())),
            (Value::Text("long".into()), Value::List((0..300).map(Value::Int).collect())),
        ]);
        let node = Node::from_value(&v).unwrap();
        let file = File { root: node, tail: vec![] };
        let back = reread(&file);
        assert_eq!(back.root.value(&back.shared()), v);
    }

    /// Random adds, changes and removes on every real file in $BLUE_FILES; after each one the
    /// file is written, read back, and every value compared with what it should be.
    /// Run with: BLUE_FILES=/path cargo test --lib blueraw -- --ignored
    #[test]
    #[ignore]
    fn random_edits_on_real_files_read_back_right() {
        let dir = std::env::var("BLUE_FILES").expect("BLUE_FILES");
        let mut seed: u64 = 7;
        let mut next = move |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as usize) % n.max(1)
        };
        let samples = [Value::Int(7), Value::Int(-3), Value::Int(300), Value::Int(1 << 40), Value::Float(0.25), Value::Bool(true), Value::Text("x".into()), Value::Text("Ünï".into()), Value::Tuple(vec![Value::Int(1), Value::Int(2), Value::Int(3)]), Value::Dict(vec![(Value::Text("a".into()), Value::Int(1))])];
        let mut edits = 0;
        for path in walk(std::path::Path::new(&dir)) {
            let mut file = parse(&std::fs::read(&path).unwrap()).unwrap();
            for _ in 0..25 {
                let shared = file.shared();
                let mut expect = file.root.value(&shared);
                let mut paths = Vec::new();
                dict_paths(&expect, &mut Vec::new(), &mut paths, 0);
                if paths.is_empty() {
                    break;
                }
                let keys = paths[next(paths.len())].clone();
                let path_keys: Vec<Key> = keys.iter().map(|k| Key::Value(k.clone())).collect();
                if next(2) == 0 {
                    assert!(file.remove(&path_keys).unwrap());
                    edit_value(&mut expect, &keys, None);
                } else {
                    let v = samples[next(samples.len())].clone();
                    file.put(&path_keys, Node::from_value(&v).unwrap()).unwrap();
                    edit_value(&mut expect, &keys, Some(v));
                }
                file = reread(&file);
                assert_eq!(file.root.value(&file.shared()), expect, "{} after {keys:?}", path.display());
                edits += 1;
            }
        }
        assert!(edits > 0);
        eprintln!("{edits} edits read back right");
    }

    fn dict_paths(v: &Value, at: &mut Vec<Value>, out: &mut Vec<Vec<Value>>, depth: usize) {
        let Value::Dict(entries) = v else { return };
        if depth > 3 {
            return;
        }
        for (k, child) in entries {
            if entries.iter().filter(|(k2, _)| k2 == k).count() > 1 {
                continue;
            }
            at.push(k.clone());
            out.push(at.clone());
            dict_paths(child, at, out, depth + 1);
            at.pop();
        }
    }

    fn edit_value(v: &mut Value, path: &[Value], new: Option<Value>) {
        let Value::Dict(entries) = v else { panic!("not a dict") };
        let i = entries.iter().position(|(k, _)| *k == path[0]);
        if path.len() == 1 {
            match (i, new) {
                (Some(i), Some(n)) => entries[i].1 = n,
                (None, Some(n)) => entries.push((path[0].clone(), n)),
                (Some(i), None) => {
                    entries.remove(i);
                }
                (None, None) => {}
            }
        } else {
            edit_value(&mut entries[i.expect("on the way")].1, &path[1..], new);
        }
    }

    /// Every real settings file in $BLUE_FILES (a folder) writes back byte for byte.
    /// Run with: BLUE_FILES=/path cargo test --lib blueraw -- --ignored
    #[test]
    #[ignore]
    fn real_files_write_back_byte_for_byte() {
        let dir = std::env::var("BLUE_FILES").expect("BLUE_FILES");
        let mut checked = 0;
        for entry in walk(std::path::Path::new(&dir)) {
            let bytes = std::fs::read(&entry).unwrap();
            let file = parse(&bytes).unwrap_or_else(|e| panic!("{}: {e}", entry.display()));
            assert_eq!(file.write(), bytes, "{}", entry.display());
            checked += 1;
        }
        assert!(checked > 0);
        eprintln!("{checked} files identical");
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(walk(&path));
            } else if path.extension().is_some_and(|e| e == "dat") {
                out.push(path);
            }
        }
        out
    }
}
