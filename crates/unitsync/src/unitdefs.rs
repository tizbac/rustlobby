// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal parser for Spring/Lua unit definition files (`units/<name>.lua`).
//!
//! Modern Spring games ship unit definitions as Lua tables like:
//! `return { armack = { name = "...", maxdamage = 840, buildoptions = {...} } }`.
//! Only the subset used by those files is supported (tables, strings, numbers,
//! booleans, nil, `[n] =` array entries and `--` comments).

#[derive(Debug, Clone, PartialEq)]
pub enum LuaVal {
    Nil,
    Bool(bool),
    Num(f64),
    Str(String),
    Table(Vec<(LuaKey, LuaVal)>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum LuaKey {
    Idx(u32),
    Name(String),
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> P<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn ws(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_ascii_whitespace() => self.i += 1,
                Some(b'-') if self.b.get(self.i + 1) == Some(&b'-') => {
                    // line comment or long comment
                    if self.b.get(self.i + 2) == Some(&b'[') {
                        self.i += 3;
                        while self.i < self.b.len() {
                            if self.b[self.i] == b']' && self.b.get(self.i + 1) == Some(&b'=')
                                || self.b[self.i] == b']'
                            {
                                // find closing ]]
                                if self.b.get(self.i + 1) == Some(&b']') {
                                    self.i += 2;
                                    break;
                                }
                            }
                            self.i += 1;
                        }
                    } else {
                        while self.i < self.b.len() && self.b[self.i] != b'\n' {
                            self.i += 1;
                        }
                    }
                }
                _ => break,
            }
        }
    }

    fn word(&mut self) -> Option<String> {
        let start = self.i;
        while self
            .peek()
            .map(|c| c.is_ascii_alphanumeric() || c == b'_')
            .unwrap_or(false)
        {
            self.i += 1;
        }
        if self.i == start {
            None
        } else {
            Some(String::from_utf8_lossy(&self.b[start..self.i]).into_owned())
        }
    }

    fn string(&mut self) -> Option<String> {
        let q = self.peek()?;
        if q != b'"' && q != b'\'' {
            return None;
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            if c == q {
                return Some(out);
            }
            if c == b'\\' {
                let e = self.b.get(self.i).copied()?;
                self.i += 1;
                match e {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'\\' => out.push('\\'),
                    b'"' => out.push('"'),
                    b'\'' => out.push('\''),
                    b'0' => out.push('\0'),
                    other => out.push(other as char),
                }
            } else {
                out.push(c as char);
            }
        }
        None
    }

    fn number(&mut self) -> Option<f64> {
        let start = self.i;
        if matches!(self.peek(), Some(b'-') | Some(b'+')) {
            self.i += 1;
        }
        let mut digits = 0;
        while self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
            self.i += 1;
            digits += 1;
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            while self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                self.i += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return None;
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.peek(), Some(b'-') | Some(b'+')) {
                self.i += 1;
            }
            if self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                while self.peek().map(|c| c.is_ascii_digit()).unwrap_or(false) {
                    self.i += 1;
                }
            } else {
                self.i = save;
            }
        }
        String::from_utf8_lossy(&self.b[start..self.i])
            .parse::<f64>()
            .ok()
    }

    fn value(&mut self) -> Option<LuaVal> {
        self.ws();
        match self.peek()? {
            b'{' => self.table(),
            b'"' | b'\'' => self.string().map(LuaVal::Str),
            b'[' => {
                // long string [[...]] used as value is rare; treat as table
                self.table()
            }
            c if c.is_ascii_digit() || c == b'-' || c == b'+' => self.number().map(LuaVal::Num),
            _ => {
                let w = self.word()?;
                match w.as_str() {
                    "true" => Some(LuaVal::Bool(true)),
                    "false" => Some(LuaVal::Bool(false)),
                    "nil" => Some(LuaVal::Nil),
                    _ => Some(LuaVal::Str(w)),
                }
            }
        }
    }

    fn table(&mut self) -> Option<LuaVal> {
        if self.peek()? != b'{' {
            return None;
        }
        self.i += 1;
        let mut entries: Vec<(LuaKey, LuaVal)> = Vec::new();
        loop {
            self.ws();
            match self.peek()? {
                b'}' => {
                    self.i += 1;
                    return Some(LuaVal::Table(entries));
                }
                b',' | b';' => {
                    self.i += 1;
                    continue;
                }
                b'[' => {
                    self.i += 1;
                    self.ws();
                    let n = self.number()?;
                    self.ws();
                    if self.peek()? != b']' {
                        return None;
                    }
                    self.i += 1;
                    self.ws();
                    if self.peek()? != b'=' {
                        return None;
                    }
                    self.i += 1;
                    let v = self.value()?;
                    entries.push((LuaKey::Idx(n.max(1.0) as u32 - 1), v));
                }
                c if c.is_ascii_alphabetic() || c == b'_' => {
                    let name = self.word()?;
                    self.ws();
                    if self.peek()? != b'=' {
                        // bare value in array
                        let v = LuaVal::Str(name);
                        entries.push((LuaKey::Idx(entries.len() as u32), v));
                        continue;
                    }
                    self.i += 1;
                    let v = self.value()?;
                    entries.push((LuaKey::Name(name), v));
                }
                c if c == b'"' || c == b'\'' => {
                    let name = self.string()?;
                    self.ws();
                    if self.peek()? != b'=' {
                        return None;
                    }
                    self.i += 1;
                    let v = self.value()?;
                    entries.push((LuaKey::Name(name), v));
                }
                _ => {
                    let v = self.value()?;
                    entries.push((LuaKey::Idx(entries.len() as u32), v));
                }
            }
        }
    }
}

/// Parse a unit definition Lua file and return its table.
pub fn parse_unit_lua(src: &str) -> Option<LuaVal> {
    let mut p = P {
        b: src.as_bytes(),
        i: 0,
    };
    p.ws();
    if p.peek() == Some(b'r') {
        // "return" keyword
        let save = p.i;
        if p.word().as_deref() == Some("return") {
            p.ws();
        } else {
            p.i = save;
        }
    }
    p.table()
}

impl LuaVal {
    pub fn get<'a>(&'a self, key: &str) -> Option<&'a LuaVal> {
        match self {
            LuaVal::Table(entries) => entries
                .iter()
                .find(|(k, _)| matches!(k, LuaKey::Name(n) if n == key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            LuaVal::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            LuaVal::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> bool {
        matches!(self, LuaVal::Bool(true))
    }

    /// Collect string array entries (e.g. buildoptions).
    pub fn as_str_list(&self) -> Vec<String> {
        match self {
            LuaVal::Table(entries) => entries
                .iter()
                .filter_map(|(_, v)| v.as_str().map(|s| s.to_string()))
                .collect(),
            _ => Vec::new(),
        }
    }
}

/// Parse a TA-style morph definition file
/// (`local morphDefs = { unit = { into = 'target', ... }, ... }`).
/// Returns unit -> morph targets.
pub fn parse_morph_defs(src: &str) -> Option<Vec<(String, Vec<String>)>> {
    let idx = src.find("morphDefs")?;
    let eq = src[idx..].find('=')? + idx;
    let open = src[eq..].find('{')? + eq;
    let mut p = P { b: src.as_bytes(), i: open };
    let val = p.table()?;
    let LuaVal::Table(entries) = val else {
        return Some(Vec::new());
    };
    let mut out = Vec::new();
    for (k, v) in entries {
        let LuaKey::Name(unit) = k else { continue };
        let targets = match v {
            LuaVal::Table(inner) => inner
                .iter()
                .filter_map(|(ik, iv)| match ik {
                    LuaKey::Name(n) if n == "into" => iv.as_str().map(|t| t.to_string()),
                    _ => None,
                })
                .collect(),
            LuaVal::Str(t) => vec![t.clone()],
            _ => Vec::new(),
        };
        if !targets.is_empty() {
            out.push((unit.clone(), targets));
        }
    }
    Some(out)
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UnitWeapon {
    pub name: String,
    pub damage: f64,
    pub reloadtime: f64,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct UnitRaw {
    pub name: String,
    pub human: String,
    pub health: f64,
    pub build_energy: f64,
    pub build_metal: f64,
    pub build_time: f64,
    pub builder: bool,
    pub category: String,
    pub objectname: String,
    pub footprintx: u32,
    pub footprintz: u32,
    pub build_options: Vec<String>,
    /// Morph targets (TA-style mods such as Tech Annihilation).
    pub morphs: Vec<String>,
    pub weapons: Vec<UnitWeapon>,
}

/// Approximate damage-per-second from the unit's own weapon definitions.
pub fn unit_dps(u: &UnitRaw) -> f64 {
    u.weapons
        .iter()
        .filter(|w| w.reloadtime > 0.0)
        .map(|w| w.damage / w.reloadtime)
        .sum()
}

/// Extract the interesting fields from a parsed unit definition table.
pub fn extract_unit(name: &str, v: &LuaVal) -> Option<UnitRaw> {
    let def = v
        .get(name)
        .or_else(|| {
            // Some files wrap a single unit; fall back to first table entry.
            match v {
                LuaVal::Table(entries) => entries.first().map(|(_, val)| val),
                _ => None,
            }
        })?;
    let weapons = def
        .get("weapondefs")
        .and_then(|w| match w {
            LuaVal::Table(entries) => Some(entries),
            _ => None,
        })
        .map(|entries| {
            entries
                .iter()
                .filter_map(|(k, wv)| {
                    let wname = match k {
                        LuaKey::Name(n) => n.clone(),
                        LuaKey::Idx(i) => i.to_string(),
                    };
                    let damage = wv
                        .get("damage")
                        .and_then(|d| d.get("default").and_then(|d| d.as_f64()))
                        .unwrap_or(0.0);
                    let reload = wv.get("reloadtime").and_then(|r| r.as_f64()).unwrap_or(0.0);
                    if damage <= 0.0 && reload <= 0.0 {
                        return None;
                    }
                    Some(UnitWeapon {
                        name: wname,
                        damage,
                        reloadtime: reload,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Some(UnitRaw {
        name: name.to_string(),
        human: def
            .get("name")
            .and_then(|n| n.as_str())
            .unwrap_or(name)
            .to_string(),
        health: def.get("maxdamage").and_then(|d| d.as_f64()).unwrap_or(0.0),
        build_energy: def
            .get("buildcostenergy")
            .and_then(|d| d.as_f64())
            .unwrap_or(0.0),
        build_metal: def
            .get("buildcostmetal")
            .and_then(|d| d.as_f64())
            .unwrap_or(0.0),
        build_time: def.get("buildtime").and_then(|d| d.as_f64()).unwrap_or(0.0),
        builder: def.get("builder").map(|b| b.as_bool()).unwrap_or(false),
        category: def
            .get("category")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string(),
        objectname: def
            .get("objectname")
            .and_then(|o| o.as_str())
            .unwrap_or(name)
            .to_string(),
        footprintx: def.get("footprintx").and_then(|f| f.as_f64()).unwrap_or(1.0) as u32,
        footprintz: def.get("footprintz").and_then(|f| f.as_f64()).unwrap_or(1.0) as u32,
        build_options: def.get("buildoptions").map(|b| b.as_str_list()).unwrap_or_default(),
        morphs: def
            .get("morphs")
            .or_else(|| def.get("morph"))
            .map(|m| match m {
                LuaVal::Table(entries) => entries
                    .iter()
                    .filter_map(|(_, v)| match v {
                        LuaVal::Str(t) => Some(t.clone()),
                        LuaVal::Table(inner) => inner
                            .iter()
                            .find(|(k, _)| {
                                matches!(k, LuaKey::Name(n)
                                    if n == "into" || n == "name" || n == "unit" || n == "target")
                            })
                            .and_then(|(_, nv)| nv.as_str().map(|t| t.to_string())),
                        _ => None,
                    })
                    .collect(),
                LuaVal::Str(t) => vec![t.clone()],
                _ => Vec::new(),
            })
            .unwrap_or_default(),
        weapons,
    })
}