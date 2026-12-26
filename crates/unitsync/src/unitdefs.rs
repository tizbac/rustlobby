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
            c if c.is_ascii_digit() || c == b'-' || c == b'+' => {
                let mut n = self.number()?;
                // Tolerate simple arithmetic in numeric fields
                // (e.g. `buildtime = 0.75 * 1.5 * 5500`).
                loop {
                    self.ws();
                    let op = self.peek();
                    if op != Some(b'*') && op != Some(b'/') {
                        break;
                    }
                    self.i += 1;
                    self.ws();
                    let rhs = self.number()?;
                    if op == Some(b'*') {
                        n *= rhs;
                    } else if rhs != 0.0 {
                        n /= rhs;
                    }
                }
                Some(LuaVal::Num(n))
            }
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
                    if self.peek() == Some(b'=') {
                        self.i += 1;
                        let v = self.value()?;
                        entries.push((LuaKey::Name(name), v));
                    } else {
                        // Bare string entry in an array table (e.g. string
                        // lists inside feature/weapon tables).
                        entries.push((
                            LuaKey::Idx(entries.len() as u32),
                            LuaVal::Str(name),
                        ));
                    }
                }
                _ => {
                    let v = self.value()?;
                    entries.push((LuaKey::Idx(entries.len() as u32), v));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FBI_SAMPLE: &str = r#"
[UNITINFO]
{
    // comment
    name=Aven Defender;
    category=AVEN LEVEL2 WEAPON;
    objectName=aven_defender.3do;
    buildPic=aven_defender.png;
    maxDamage=1150;
    footprintx=2;
    footprintz=2;
    builder=1;
    weapon1=aven_defender_missile;
    weapon2=backup_laser;
    [CustomParams]
    {
        builtBy=aven_l1builder, aven_l2builder;
    }
    buildCostEnergy=1397;//#AUTO#
    buildCostMetal=279;
    buildTime=3331;
}
"#;

    #[test]
    fn parses_legacy_fbi_unit() {
        let raw = parse_fbi_unit("aven_defender", FBI_SAMPLE).expect("fbi parsed");
        assert_eq!(raw.human, "Aven Defender");
        assert_eq!(raw.health, 1150.0);
        assert_eq!(raw.build_energy, 1397.0);
        assert_eq!(raw.build_metal, 279.0);
        assert_eq!(raw.build_time, 3331.0);
        assert!(raw.builder);
        assert_eq!(raw.category, "AVEN LEVEL2 WEAPON");
        assert_eq!(raw.objectname, "aven_defender.3do");
        assert_eq!(raw.build_pic, "aven_defender.png");
        assert_eq!(raw.footprintx, 2);
        assert_eq!(raw.footprintz, 2);
        assert_eq!(raw.built_by, vec!["aven_l1builder", "aven_l2builder"]);
        let names: Vec<_> = raw.weapons.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["aven_defender_missile", "backup_laser"]);
    }

    #[test]
    fn parses_legacy_tdf_weapons() {
        let src = r#"
[aven_defender_missile]
{
    name=Missile;
    reloadTime=2.5;
    [DAMAGE]
    {
        default=300;
        armor_heavy=150;
    }
}
"#;
        let defs = parse_tdf_weapons(src);
        assert_eq!(defs, vec![("aven_defender_missile".to_string(), 300.0, 2.5)]);
    }

    #[test]
    fn parses_lua_string_arrays_and_arithmetic() {
        let src = r#"
return {
    armaak = {
        buildtime = 0.75 * 1.5 * 5500,
        customparams = {
            deathceg = { "deathceg2", "deathceg3" },
        },
        weapons = {
            [1] = { def = "ARMAAKBOT_MISSILE1" },
        },
        weapondefs = {
            ARMAAKBOT_MISSILE1 = {
                damage = { default = 100 },
                reloadtime = 2,
            },
        },
    },
}
"#;
        let lua = parse_unit_lua(src).expect("lua parsed");
        let raw = extract_unit("armaak", &lua).expect("unit extracted");
        assert_eq!(raw.build_time, 6187.5);
        assert_eq!(raw.weapons.len(), 1);
        assert_eq!(raw.weapons[0].name, "ARMAAKBOT_MISSILE1");
        assert_eq!(raw.weapons[0].damage, 100.0);
        assert_eq!(raw.weapons[0].reloadtime, 2.0);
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

/// A parsed TDF/FBI section (`[NAME] { key=value; ... }`), case-insensitive
/// keys. Used by legacy `.fbi` unit definitions and `.tdf` weapon files.
#[derive(Debug, Clone, Default)]
pub struct TdfBlock {
    pub name: String,
    /// Lower-case keys and trimmed string values.
    pub props: Vec<(String, String)>,
    pub children: Vec<TdfBlock>,
}

impl TdfBlock {
    pub fn prop(&self, key: &str) -> Option<&str> {
        let key = key.to_ascii_lowercase();
        self.props
            .iter()
            .rev()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&TdfBlock> {
        self.children
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
    }
}

struct TdfParser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> TdfParser<'a> {
    fn skip_ws(&mut self) {
        loop {
            while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() {
                self.i += 1;
            }
            if self.b.get(self.i) == Some(&b'/') && self.b.get(self.i + 1) == Some(&b'/') {
                self.i += 2;
                while self.i < self.b.len() && self.b[self.i] != b'\n' {
                    self.i += 1;
                }
                continue;
            }
            if self.b.get(self.i) == Some(&b'/') && self.b.get(self.i + 1) == Some(&b'*') {
                self.i += 2;
                while self.i + 1 < self.b.len()
                    && !(self.b[self.i] == b'*' && self.b[self.i + 1] == b'/')
                {
                    self.i += 1;
                }
                self.i = (self.i + 2).min(self.b.len());
                continue;
            }
            break;
        }
    }

    fn parse_block(&mut self, name: String) -> TdfBlock {
        // Caller verified `{` at the current position.
        self.i += 1;
        let mut block = TdfBlock {
            name,
            props: Vec::new(),
            children: Vec::new(),
        };
        loop {
            self.skip_ws();
            if self.i >= self.b.len() {
                break;
            }
            match self.b[self.i] {
                b'}' => {
                    self.i += 1;
                    break;
                }
                b'[' => {
                    self.i += 1;
                    let start = self.i;
                    while self.i < self.b.len() && self.b[self.i] != b']' && self.b[self.i] != b'\n' {
                        self.i += 1;
                    }
                    let child_name =
                        String::from_utf8_lossy(&self.b[start..self.i]).trim().to_string();
                    if self.i < self.b.len() && self.b[self.i] == b']' {
                        self.i += 1;
                    }
                    self.skip_ws();
                    if self.b.get(self.i) == Some(&b'{') {
                        let child = self.parse_block(child_name);
                        block.children.push(child);
                    }
                    continue;
                }
                _ => {}
            }
            // Key=value statement; both keys and values end at `;`, newline or `}`.
            let key_start = self.i;
            while self.i < self.b.len()
                && !matches!(self.b[self.i], b'=' | b';' | b'\n' | b'\r' | b'}')
            {
                self.i += 1;
            }
            if self.b.get(self.i) != Some(&b'=') {
                if self.i < self.b.len() && self.b[self.i] != b'}' {
                    self.i += 1;
                }
                continue;
            }
            let key = String::from_utf8_lossy(&self.b[key_start..self.i])
                .trim()
                .to_ascii_lowercase();
            self.i += 1;
            let val_start = self.i;
            while self.i < self.b.len() && !matches!(self.b[self.i], b';' | b'\n' | b'\r' | b'}') {
                if self.b.get(self.i) == Some(&b'/') && self.b.get(self.i + 1) == Some(&b'/') {
                    break;
                }
                if self.b.get(self.i) == Some(&b'/') && self.b.get(self.i + 1) == Some(&b'*') {
                    break;
                }
                self.i += 1;
            }
            let val = String::from_utf8_lossy(&self.b[val_start..self.i])
                .trim()
                .to_string();
            if !key.is_empty() {
                block.props.push((key, val));
            }
            if self.b.get(self.i) == Some(&b';') {
                self.i += 1;
            }
        }
        block
    }
}

/// Parse a TDF/FBI file into top-level sections.
pub fn parse_tdf(src: &str) -> Vec<TdfBlock> {
    let mut p = TdfParser {
        b: src.as_bytes(),
        i: 0,
    };
    let mut out = Vec::new();
    loop {
        p.skip_ws();
        if p.i >= p.b.len() {
            break;
        }
        if p.b[p.i] == b'[' {
            p.i += 1;
            let start = p.i;
            while p.i < p.b.len() && p.b[p.i] != b']' && p.b[p.i] != b'\n' {
                p.i += 1;
            }
            let name = String::from_utf8_lossy(&p.b[start..p.i]).trim().to_string();
            if p.i < p.b.len() && p.b[p.i] == b']' {
                p.i += 1;
            }
            p.skip_ws();
            if p.b.get(p.i) == Some(&b'{') {
                out.push(p.parse_block(name));
            }
        } else {
            // Skip junk outside sections.
            p.i += 1;
        }
    }
    out
}

fn parse_boolish(s: &str) -> bool {
    matches!(
        s.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

fn split_list(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c.is_ascii_whitespace())
        .map(|x| x.trim())
        .filter(|x| !x.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_num(s: Option<&str>) -> f64 {
    s.and_then(|v| v.trim().parse::<f64>().ok())
        .unwrap_or(0.0)
}

/// Parse a legacy Spring `.fbi` unit definition (`[UNITINFO] { ... }`).
pub fn parse_fbi_unit(name: &str, src: &str) -> Option<UnitRaw> {
    let blocks = parse_tdf(src);
    let root = blocks
        .iter()
        .find(|b| b.name.eq_ignore_ascii_case("UNITINFO"))
        .or_else(|| blocks.first())?;
    let mut build_options = Vec::new();
    if let Some(v) = root.prop("buildoptions") {
        build_options = split_list(v);
    }
    let mut built_by = Vec::new();
    for child in &root.children {
        if child.name.eq_ignore_ascii_case("customparams") {
            if let Some(v) = child.prop("builtby") {
                built_by.extend(split_list(v));
            }
        }
    }
    // Weapon slots: weapon1, weapon2, ... (also tolerate weapon0).
    let mut weapon_slots: Vec<(u32, String)> = Vec::new();
    for (k, v) in &root.props {
        if let Some(rest) = k.strip_prefix("weapon") {
            if let Ok(n) = rest.parse::<u32>() {
                if !v.trim().is_empty() && v.trim() != "0" {
                    weapon_slots.push((n, v.trim().to_string()));
                }
            }
        }
    }
    weapon_slots.sort_by_key(|(n, _)| *n);
    let weapons = weapon_slots
        .into_iter()
        .map(|(_, wname)| UnitWeapon {
            name: wname,
            damage: 0.0,
            reloadtime: 0.0,
        })
        .collect();
    let objectname = root
        .prop("objectname")
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
        .to_string();
    let human = root
        .prop("name")
        .filter(|s| !s.is_empty())
        .unwrap_or(name)
        .to_string();
    Some(UnitRaw {
        name: name.to_string(),
        human,
        health: parse_num(root.prop("maxdamage")),
        build_energy: parse_num(root.prop("buildcostenergy")),
        build_metal: parse_num(root.prop("buildcostmetal")),
        build_time: parse_num(root.prop("buildtime")),
        builder: root.prop("builder").map(parse_boolish).unwrap_or(false),
        category: root.prop("category").unwrap_or("").to_string(),
        objectname,
        footprintx: parse_num(root.prop("footprintx")).max(1.0) as u32,
        footprintz: parse_num(root.prop("footprintz")).max(1.0) as u32,
        build_options,
        built_by,
        morphs: Vec::new(),
        build_pic: root.prop("buildpic").unwrap_or("").to_string(),
        weapons,
    })
}

/// Parse legacy `.tdf` weapon definitions into name -> (default damage, reload).
/// Handles files such as Metal Factions' `weapons/weapons.tdf`.
pub fn parse_tdf_weapons(src: &str) -> Vec<(String, f64, f64)> {
    let mut out = Vec::new();
    for block in parse_tdf(src) {
        let name = block.name.trim();
        if name.is_empty() {
            continue;
        }
        let reload = parse_num(block.prop("reloadtime"));
        let damage = block
            .child("damage")
            .and_then(|d| d.prop("default"))
            .or_else(|| block.prop("damage"))
            .and_then(|v| v.trim().parse::<f64>().ok())
            .unwrap_or(0.0);
        if reload > 0.0 || damage > 0.0 {
            out.push((name.to_ascii_lowercase(), damage, reload));
        }
    }
    out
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
    /// Builders declared by the unit (`builtBy` custom param, legacy FBIs).
    #[serde(default)]
    pub built_by: Vec<String>,
    /// Morph targets (TA-style mods such as Tech Annihilation).
    pub morphs: Vec<String>,
    /// Optional `buildPic` filename from legacy FBI definitions.
    #[serde(default)]
    pub build_pic: String,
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
    let mut built_by: Vec<String> = Vec::new();
    if let Some(cp) = def.get("customparams") {
        if let Some(v) = cp.get("builtby").and_then(|v| v.as_str()) {
            built_by.extend(split_list(v));
        }
    }
    let built_by = built_by;
    let build_pic = def
        .get("buildpic")
        .or_else(|| def.get("iconname"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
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
        built_by,
        build_pic,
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
