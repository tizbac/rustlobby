// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Minimal TA 3DO model parser (geometry only), enough for a static 3D unit
//! preview. Layout follows the engine's `rts/Rendering/Models/3DOParser.cpp`:
//! big-endian ints, vertices as 3x i32 scaled by 1/65536 (z negated),
//! primitives referencing uint16 vertex indices and a texture name.

pub const SCALE: f32 = 1.0 / 65536.0;

#[derive(Debug, Clone)]
pub struct Prim3do {
    pub indices: Vec<u32>,
    pub texture: String,
}

#[derive(Debug, Clone)]
pub struct Piece3do {
    pub verts: Vec<[f32; 3]>,
    pub prims: Vec<Prim3do>,
}

fn i32be(b: &[u8], off: usize) -> Option<i32> {
    let mut a = [0u8; 4];
    a.copy_from_slice(&b[off..off + 4]);
    Some(i32::from_le_bytes(a))
}

fn u16be(b: &[u8], off: usize) -> Option<u16> {
    let mut a = [0u8; 2];
    a.copy_from_slice(&b[off..off + 2]);
    Some(u16::from_le_bytes(a))
}

fn cstr(b: &[u8], off: usize) -> String {
    if off <= 0 || off >= b.len() {
        return String::new();
    }
    let start = off as usize;
    let mut end = start;
    while end < b.len() && b[end] != 0 {
        end += 1;
    }
    String::from_utf8_lossy(&b[start..end])
        .trim()
        .to_string()
}

fn parse_piece(
    b: &[u8],
    off: usize,
    parent: [f32; 3],
    out: &mut Vec<Piece3do>,
    depth: usize,
) {
    if depth > 8 || off + 52 > b.len() {
        return;
    }
    let nverts = i32be(b, off + 4).unwrap_or(0);
    let nprims = i32be(b, off + 8).unwrap_or(0);
    let selprim = i32be(b, off + 12).unwrap_or(-1);
    let ox = i32be(b, off + 16).unwrap_or(0) as f32 * SCALE;
    let oy = i32be(b, off + 20).unwrap_or(0) as f32 * SCALE;
    let oz = i32be(b, off + 24).unwrap_or(0) as f32 * SCALE;
    let off_verts = i32be(b, off + 36).unwrap_or(0);
    let off_prims = i32be(b, off + 40).unwrap_or(0);
    let off_child = i32be(b, off + 48).unwrap_or(0);
    let off_sibling = i32be(b, off + 44).unwrap_or(0);
    let mut verts: Vec<[f32; 3]> = Vec::new();
    let mut prims: Vec<Prim3do> = Vec::new();
    let verts_ok = off_verts > 0 && nverts > 0 && nverts <= 100_000;
    if verts_ok {
        verts.reserve(nverts as usize);
        for i in 0..nverts {
            let o = off_verts as usize + i as usize * 12;
            if o + 12 > b.len() {
                break;
            }
            let x = i32be(b, o).unwrap_or(0) as f32 * SCALE;
            let y = i32be(b, o + 4).unwrap_or(0) as f32 * SCALE;
            let z = -(i32be(b, o + 8).unwrap_or(0) as f32 * SCALE);
            verts.push([x + parent[0], y + parent[1], z + parent[2]]);
        }
    }
    if verts_ok && off_prims > 0 && nprims > 0 && nprims < 100_000 {
        for a in 0..nprims {
            if a == selprim {
                continue;
            }
            let base = off_prims as usize + a as usize * 32;
            if base + 32 > b.len() {
                break;
            }
            let nidx = i32be(b, base + 4).unwrap_or(0);
            let off_idx = i32be(b, base + 12).unwrap_or(0);
            let off_tex = i32be(b, base + 16).unwrap_or(0);
            if nidx < 3 || off_idx <= 0 {
                continue;
            }
            let mut indices = Vec::with_capacity(nidx as usize);
            for k in 0..nidx {
                let o = off_idx as usize + k as usize * 2;
                if o + 2 > b.len() {
                    break;
                }
                indices.push(u16be(b, o).unwrap_or(0) as u32);
            }
            if indices.len() < 3 {
                continue;
            }
            prims.push(Prim3do {
                indices,
                texture: cstr(b, off_tex as usize),
            });
        }
    }
    if !verts.is_empty() && !prims.is_empty() {
        out.push(Piece3do { verts, prims });
    }
    let nparent = [parent[0] + ox, parent[1] + oy, parent[2] + oz];
    if off_child > 0 {
        parse_piece(b, off_child as usize, nparent, out, depth + 1);
    }
    if off_sibling > 0 {
        parse_piece(b, off_sibling as usize, parent, out, depth + 1);
    }
}

/// Parse a 3DO file into pieces (geometry + per-primitive texture names).
pub fn parse_3do(bytes: &[u8]) -> Result<Vec<Piece3do>, String> {
    if bytes.len() < 52 {
        return Err("3do too small".into());
    }
    let mut out = Vec::new();
    parse_piece(bytes, 0, [0.0, 0.0, 0.0], &mut out, 0);
    if out.is_empty() {
        return Err("no geometry found in 3do".into());
    }
    Ok(out)
}
// ---------------------------------------------------------------------------
// Common mesh + DAE (Collada) support
// ---------------------------------------------------------------------------

/// One textured triangle in a common representation.
#[derive(Debug, Clone)]
pub struct Tri3d {
    pub v: [u32; 3],
    pub uv: [u32; 3],
    pub texture: String,
}

/// Common mesh used by the 3D unit viewer (3DO and DAE both map to this).
#[derive(Debug, Clone, Default)]
pub struct Mesh3d {
    pub verts: Vec<[f32; 3]>,
    /// Parallel to `verts` when present, else empty.
    pub normals: Vec<[f32; 3]>,
    /// Parallel to `verts` when present, else empty.
    pub uvs: Vec<[f32; 2]>,
    pub tris: Vec<Tri3d>,
}

/// Convert parsed 3DO pieces into the common mesh (planar UVs at render time).
pub fn pieces_to_mesh(pieces: &[Piece3do]) -> Mesh3d {
    let mut mesh = Mesh3d::default();
    for piece in pieces {
        let base = mesh.verts.len() as u32;
        for v in &piece.verts {
            mesh.verts.push(*v);
        }
        for prim in &piece.prims {
            // fan-triangulate polygons
            for k in 1..prim.indices.len() - 1 {
                mesh.tris.push(Tri3d {
                    v: [
                        base + prim.indices[0],
                        base + prim.indices[k],
                        base + prim.indices[k + 1],
                    ],
                    uv: [0, 0, 0],
                    texture: prim.texture.clone(),
                });
            }
        }
    }
    mesh
}

/// Scan a Collada document for image/material texture references without a
/// full fx-API walk: image id -> path, effect id -> image id, material id ->
/// image path.
#[cfg(not(target_arch = "wasm32"))]
fn scan_dae_textures(text: &str) -> (std::collections::HashMap<String, String>, std::collections::HashMap<String, String>) {
    let mut image_path: std::collections::HashMap<String, String> = Default::default();
    let mut effect_image: std::collections::HashMap<String, String> = Default::default();
    let mut material_image: std::collections::HashMap<String, String> = Default::default();
    // image id -> init_from path
    let mut cur_image: Option<String> = None;
    // effect id -> first surface init_from (image id)
    let mut cur_effect: Option<String> = None;
    let mut cur_material: Option<String> = None;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("<image ") {
            cur_image = attr(t, "id");
        } else if t.starts_with("<init_from") {
            if let Some(img) = cur_image.clone() {
                if let Some(path) = between(t, "<init_from>", "</init_from>")
                    .or_else(|| between(t, "<init_from ", ">"))
                {
                    image_path.insert(img, path);
                }
            } else if let Some(eff) = cur_effect.clone() {
                if let Some(path) = between(t, "<init_from>", "</init_from>") {
                    effect_image.entry(eff).or_insert(path);
                }
            }
        } else if t.starts_with("</image>") {
            cur_image = None;
        } else if t.starts_with("<effect ") {
            cur_effect = attr(t, "id");
        } else if t.starts_with("</effect>") {
            cur_effect = None;
        } else if t.starts_with("<material ") {
            cur_material = attr(t, "id");
        } else if t.starts_with("</material>") {
            cur_material = None;
        } else if t.starts_with("<instance_effect") {
            if let Some(m) = cur_material.clone() {
                if let Some(url) = attr(t, "url") {
                    let eff = url.trim_start_matches('#').to_string();
                    if let Some(img) = effect_image.get(&eff) {
                        if let Some(p) = image_path.get(img) {
                            material_image.insert(m, p.clone());
                        }
                    }
                }
            }
        }
    }
    (material_image, image_path)
}

#[cfg(not(target_arch = "wasm32"))]
fn attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn between<'a>(t: &'a str, open: &str, close: &str) -> Option<String> {
    let s = t.find(open)? + open.len();
    let e = t[s..].find(close)? + s;
    Some(t[s..e].trim().to_string())
}

/// Parse a Spring S3O model into the common mesh. S3O is little-endian with
/// a flat header, a piece tree and globally referenced texture filenames.
pub fn parse_s3o(bytes: &[u8]) -> Result<Mesh3d, String> {
    fn i32le(b: &[u8], off: usize) -> Option<i32> {
        let mut a = [0u8; 4];
        a.copy_from_slice(&b[off..off + 4]);
        Some(i32::from_le_bytes(a))
    }
    fn f32le(b: &[u8], off: usize) -> Option<f32> {
        let mut a = [0u8; 4];
        a.copy_from_slice(&b[off..off + 4]);
        Some(f32::from_le_bytes(a))
    }
    fn cstr_at(b: &[u8], off: i32) -> String {
        if off <= 0 || off as usize >= b.len() {
            return String::new();
        }
        let start = off as usize;
        let mut end = start;
        while end < b.len() && b[end] != 0 {
            end += 1;
        }
        String::from_utf8_lossy(&b[start..end]).trim().to_string()
    }
    if bytes.len() < 56 {
        return Err("s3o too small".into());
    }
    if &bytes[..11] != b"Spring unit" {
        return Err("not an s3o file".into());
    }
    let tex1 = cstr_at(bytes, i32le(bytes, 44).unwrap_or(0));
    let mut mesh = Mesh3d::default();
    let root = i32le(bytes, 36).unwrap_or(0);
    fn load_piece(
        b: &[u8],
        off: i32,
        parent: [f32; 3],
        texture: &str,
        mesh: &mut Mesh3d,
        depth: usize,
    ) {
        if depth > 12 || off <= 0 || (off as usize) + 52 > b.len() {
            return;
        }
        let o = off as usize;
        let numchildren = i32le(b, o + 4).unwrap_or(0);
        let children = i32le(b, o + 8).unwrap_or(0);
        let numverts = i32le(b, o + 12).unwrap_or(0);
        let verts_off = i32le(b, o + 16).unwrap_or(0);
        let prim_type = i32le(b, o + 24).unwrap_or(0);
        let table_size = i32le(b, o + 28).unwrap_or(0);
        let table_off = i32le(b, o + 32).unwrap_or(0);
        let ox = f32le(b, o + 40).unwrap_or(0.0);
        let oy = f32le(b, o + 44).unwrap_or(0.0);
        let oz = f32le(b, o + 48).unwrap_or(0.0);
        let np: [f32; 3] = [parent[0] + ox, parent[1] + oy, parent[2] + oz];
        if numverts > 0 && verts_off > 0 && (verts_off as usize) + numverts as usize * 32 <= b.len() {
            let base = mesh.verts.len() as u32;
            for v in 0..numverts {
                let vo = verts_off as usize + v as usize * 32;
                let x = f32le(b, vo).unwrap_or(0.0) + np[0];
                let y = f32le(b, vo + 4).unwrap_or(0.0) + np[1];
                let z = f32le(b, vo + 8).unwrap_or(0.0) + np[2];
                mesh.verts.push([x, y, z]);
                let nx = f32le(b, vo + 12).unwrap_or(0.0);
                let ny = f32le(b, vo + 16).unwrap_or(1.0);
                let nz = f32le(b, vo + 20).unwrap_or(0.0);
                mesh.normals.push([nx, ny, nz]);
                let u = f32le(b, vo + 24).unwrap_or(0.0);
                let v = f32le(b, vo + 28).unwrap_or(0.0);
                mesh.uvs.push([u, v]);
            }
            if table_size > 0 && table_off > 0 {
                let mut idx: Vec<u32> = Vec::with_capacity(table_size as usize);
                for k in 0..table_size {
                    let io = table_off as usize + k as usize * 4;
                    if io + 4 > b.len() {
                        break;
                    }
                    idx.push(i32le(b, io).unwrap_or(0) as u32);
                }
                match prim_type {
                    1 => {
                        // triangle strip(s), 0xffffffff terminates a strip
                        let mut run: Vec<u32> = Vec::new();
                        for &vi in &idx {
                            if vi == 0xffff_ffff {
                                for t in run.windows(3) {
                                    mesh.tris.push(Tri3d {
                                        v: [base + t[0], base + t[1], base + t[2]],
                                        uv: [base + t[0], base + t[1], base + t[2]],
                                        texture: texture.to_string(),
                                    });
                                }
                                run.clear();
                            } else {
                                run.push(vi);
                            }
                        }
                        for t in run.windows(3) {
                            mesh.tris.push(Tri3d {
                                v: [base + t[0], base + t[1], base + t[2]],
                                uv: [base + t[0], base + t[1], base + t[2]],
                                texture: texture.to_string(),
                            });
                        }
                    }
                    2 => {
                        // quads: groups of four
                        for chunk in idx.chunks_exact(4) {
                            for t in [[chunk[0], chunk[1], chunk[2]], [chunk[0], chunk[2], chunk[3]]] {
                                mesh.tris.push(Tri3d {
                                    v: [base + t[0], base + t[1], base + t[2]],
                                    uv: [base + t[0], base + t[1], base + t[2]],
                                    texture: texture.to_string(),
                                });
                            }
                        }
                    }
                    _ => {
                        for chunk in idx.chunks_exact(3) {
                            mesh.tris.push(Tri3d {
                                v: [base + chunk[0], base + chunk[1], base + chunk[2]],
                                uv: [base + chunk[0], base + chunk[1], base + chunk[2]],
                                texture: texture.to_string(),
                            });
                        }
                    }
                }
            }
        }
        if numchildren > 0 && children > 0 {
            for c in 0..numchildren {
                let co = children as usize + c as usize * 4;
                if co + 4 > b.len() {
                    break;
                }
                let child_off = i32le(b, co).unwrap_or(0);
                load_piece(b, child_off, np, texture, mesh, depth + 1);
            }
        }
    }
    load_piece(bytes, root, [0.0, 0.0, 0.0], &tex1, &mut mesh, 0);
    if mesh.verts.is_empty() {
        return Err("no s3o geometry".into());
    }
    Ok(mesh)
}

/// Parse a Collada (.dae) model into the common mesh. Geometry comes from the
/// `dae-parser` crate; textures from a tolerant tag scan of the same source.
#[cfg(not(target_arch = "wasm32"))]
pub fn parse_dae(bytes: &[u8]) -> Result<Mesh3d, String> {
    use std::str::FromStr as _;
    use dae_parser::{ArrayElement, Document, Geometry, GeometryElement, Primitive, Source};
    let text = std::str::from_utf8(bytes).map_err(|e| format!("dae utf8: {e}"))?;
    let doc = Document::from_str(text).map_err(|e| format!("dae parse: {e:?}"))?;
    let (material_image, _images) = scan_dae_textures(text);
    let geoms = doc.local_map::<Geometry>().map_err(|e| format!("dae geometries: {e:?}"))?;
    let sources = doc.local_map::<Source>().ok();

    let mut src_floats: std::collections::HashMap<String, Vec<f32>> = Default::default();
    if let Some(smap) = &sources {
        for (_k, src) in smap.0.iter() {
            let id = src.id.clone().unwrap_or_default();
            if let Some(arr) = &src.array {
                match arr {
                    ArrayElement::Float(f) => {
                        src_floats.insert(id, f.val.to_vec());
                    }
                    ArrayElement::Int(i) => {
                        src_floats.insert(id, i.val.iter().map(|v| *v as f32).collect());
                    }
                    _ => {}
                }
            }
        }
    }
    let frag = |u: &dae_parser::Url| -> Option<String> {
        let s = u.to_string();
        let s = s.trim_start_matches('#').to_string();
        if s.is_empty() {
            None
        } else {
            Some(s)
        }
    };

    let mut mesh = Mesh3d::default();
    let mut key_to_vert: std::collections::HashMap<(u32, u32, u32, u32), u32> = Default::default();
    let add_vert = |mesh: &mut Mesh3d,
                        key_to_vert: &mut std::collections::HashMap<(u32, u32, u32, u32), u32>,
                        pos: [f32; 3],
                        uv_i: u32| -> u32 {
        let k = (
            pos[0].to_bits(),
            pos[1].to_bits(),
            pos[2].to_bits(),
            uv_i,
        );
        if let Some(existing) = key_to_vert.get(&k) {
            return *existing;
        }
        let idx = mesh.verts.len() as u32;
        mesh.verts.push(pos);
        key_to_vert.insert(k, idx);
        idx
    };

    for (_k, geom) in geoms.0.iter() {
        let mesh_el = match &geom.element {
            GeometryElement::Mesh(m) => m,
            _ => continue,
        };
        let pos_src: Option<String> = mesh_el
            .vertices
            .as_ref()
            .and_then(|v| v.inputs.get(v.position))
            .and_then(|i| frag(&i.source));
        let pos_vals: Option<&Vec<f32>> = pos_src
            .as_ref()
            .and_then(|id| src_floats.get(id));
        let Some(pos_vals) = pos_vals else { continue };
        for prim in &mesh_el.elements {
            let (inputs, data, material, vcount) = match prim {
                Primitive::Triangles(t) => (
                    t.inputs.iter().cloned().collect::<Vec<_>>(),
                    t.data.prim.as_deref().map(|p| p.to_vec()),
                    t.material.clone(),
                    None,
                ),
                Primitive::PolyList(t) => (
                    t.inputs.iter().cloned().collect::<Vec<_>>(),
                    Some(t.data.prim.to_vec()),
                    t.material.clone(),
                    Some(t.data.vcount.to_vec()),
                ),
                _ => continue,
            };
            let Some(data) = data else { continue };
            let texture = material
                .as_deref()
                .and_then(|m| material_image.get(m))
                .cloned()
                .unwrap_or_default();
            // semantic -> (source id, offset)
            let mut uv_src: Option<String> = None;
            let mut uv_off = 0usize;
            let mut vertex_off = 0usize;
            for inp in &inputs {
                let sem = format!("{:?}", inp.input.semantic).to_lowercase();
                if sem.contains("texcoord") {
                    uv_src = frag(&inp.input.source);
                    uv_off = inp.offset as usize;
                }
                if sem.contains("vertex") {
                    vertex_off = inp.offset as usize;
                }
            }
            let uv_vals: Option<&Vec<f32>> =
                uv_src.as_ref().and_then(|id| src_floats.get(id));
            let stride = inputs.len().max(1);
            let push_tri = |mesh: &mut Mesh3d,
                                key_to_vert: &mut std::collections::HashMap<(u32, u32, u32, u32), u32>,
                                a: usize,
                                b: usize,
                                c: usize| {
                let mut get = |base: usize| -> Option<u32> {
                    let vi = *data.get(base + vertex_off)? as usize;
                    let pi = vi * 3;
                    let x = *pos_vals.get(pi)?;
                    let y = *pos_vals.get(pi + 1)?;
                    let z = *pos_vals.get(pi + 2)?;
                    let uv_i = if uv_vals.is_some() {
                        *data.get(base + uv_off).unwrap_or(&0) as u32
                    } else {
                        0
                    };
                    Some(add_vert(mesh, key_to_vert, [x, y, z], uv_i))
                };
                let (Some(va), Some(vb), Some(vc)) = (
                    get(a * stride),
                    get(b * stride),
                    get(c * stride),
                ) else {
                    return;
                };
                let uv = |base: usize| -> u32 {
                    uv_vals
                        .map(|_| *data.get(base + uv_off).unwrap_or(&0) as u32)
                        .unwrap_or(0)
                };
                mesh.tris.push(Tri3d {
                    v: [va, vb, vc],
                    uv: [uv(a * stride), uv(b * stride), uv(c * stride)],
                    texture: texture.clone(),
                });
            };
            match vcount {
                None => {
                    let mut k = 0;
                    while k + 3 <= data.len() {
                        let _ = push_tri(&mut mesh, &mut key_to_vert, k, k + 1, k + 2);
                        k += 3;
                    }
                }
                Some(vcs) => {
                    let mut base = 0usize;
                    for vc in vcs.iter() {
                        let n = *vc as usize;
                        // fan triangulate polygons
                        let mut k = base;
                        while k + 3 <= base + n {
                            let _ = push_tri(&mut mesh, &mut key_to_vert, k, k + 1, k + 2);
                            k += 1;
                        }
                        base += n;
                    }
                }
            }
        }
    }
    if mesh.verts.is_empty() {
        return Err("no dae geometry".into());
    }
    Ok(mesh)
}

/// Web builds have no `dae-parser`; report unsupported instead.
#[cfg(target_arch = "wasm32")]
pub fn parse_dae(_bytes: &[u8]) -> Result<Mesh3d, String> {
    Err("dae models are not supported in the web build".into())
}
