//! 超星加密字体反混淆 —— 对应 `api/cxsecret_font.py` + `api/font_decoder.py`。
//!
//! 章节测验的题干/选项常被学习通用自定义字体加密：页面内嵌一段 base64 的 TTF，
//! 文字里的每个字符被替换成该字体里的"同形异码"字符，题库查询前必须还原。
//!
//! 还原原理（与原实现一致）：
//! 1. 解析内嵌 TTF 的 `glyf` 表，按字形轮廓坐标算 MD5（`x y onCurve` 逐点拼接）；
//! 2. 用同一算法预先算好的全字形哈希表（`resource/font_map_table.json`）反查，
//!    得到该字形对应的真实 Unicode 字符；
//! 3. 逐字符替换，并规整康熙部首等异体字。
//!
//! 哈希表 3 万余条，随应用内嵌（编译期 include），无需运行时下载。
//!
//! 这里手写 TTF 解析（不引入 ttf-parser 等依赖）——只实现还原所需的最小子集：
//! `maxp`/`head`/`loca`/`glyf`/`cmap`/`post`。字形命名规则与 fontTools 对齐：
//! post 表格式 2.0 给出名字，其余情况从 Unicode cmap 推导（AGL 名或 `uniXXXX`）。

use std::collections::HashMap;
use std::sync::OnceLock;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use md5::{Digest, Md5};

use super::error::{CxError, Result};

/// 字形哈希反查表（hash -> 字形名，如 `uni4E00`）。
static HASH_MAP: OnceLock<HashMap<String, String>> = OnceLock::new();

/// 康熙部首 → 常规汉字（对应 KX_RADICALS_TAB）。
const KX_RADICALS: &str = "⼀⼁⼂⼃⼄⼅⼆⼇⼈⼉⼊⼋⼌⼍⼎⼏⼐⼑⼒⼓⼔⼕⼖⼗⼘⼙⼚⼛⼜⼝⼞⼟⼠⼡⼢⼣⼤⼥⼦⼧⼨⼩⼪⼫⼬⼭⼮⼯⼰⼱⼲⼳⼴⼵⼶⼷⼸⼹⼺⼻⼼⼽⼾⼿⽀⽁⽂⽃⽄⽅⽆⽇⽈⽉⽊⽋⽌⽍⽎⽏⽐⽑⽒⽓⽔⽕⽖⽗⽘⽙⽚⽛⽜⽝⽞⽟⽠⽡⽢⽣⽤⽥⽦⽧⽨⽩⽪⽫⽬⽭⽮⽯⽰⽱⽲⽳⽴⽵⽶⽷⽸⽹⽺⽻⽼⽽⽾⽿⾀⾁⾂⾃⾄⾅⾆⾇⾈⾉⾊⾋⾌⾍⾎⾏⾐⾑⾒⾓⾔⾕⾖⾗⾘⾙⾚⾛⾜⾝⾞⾟⾠⾡⾢⾣⾤⾥⾦⾧⾨⾩⾪⾫⾬⾭⾮⾯⾰⾱⾲⾳⾴⾵⾶⾷⾸⾹⾺⾻⾼髙⾽⾾⾿⿀⿁⿂⿃⿄⿅⿆⿇⿈⿉⿊⿋⿌⿍⿎⿏⿐⿑⿒⿓⿔⿕⺠⻬⻩⻢⻜⻅⺟⻓";
const KX_HANZI: &str = "一丨丶丿乙亅二亠人儿入八冂冖冫几凵刀力勹匕匚匸十卜卩厂厶又口囗土士夂夊夕大女子宀寸小尢尸屮山巛工己巾干幺广廴廾弋弓彐彡彳心戈戶手支攴文斗斤方无日曰月木欠止歹殳毋比毛氏气水火爪父爻爿片牙牛犬玄玉瓜瓦甘生用田疋疒癶白皮皿目矛矢石示禸禾穴立竹米糸缶网羊羽老而耒耳聿肉臣自至臼舌舛舟艮色艸虍虫血行衣襾見角言谷豆豕豸貝赤走足身車辛辰辵邑酉采里金長門阜隶隹雨青非面革韋韭音頁風飛食首香馬骨高高髟鬥鬯鬲鬼魚鳥鹵鹿麥麻黃黍黑黹黽鼎鼓鼠鼻齊齒龍龜龠民齐黄马飞见母长";

fn load_hash_map() -> HashMap<String, String> {
    // 编译期内嵌：表是静态资源，运行期只读。
    let raw = include_str!("../../resources/font_map_table.json");
    let char_map: HashMap<String, String> = serde_json::from_str(raw).unwrap_or_default();
    char_map
        .into_iter()
        .map(|(char_name, hash)| (hash, char_name))
        .collect()
}

/// 字体解密上下文（每个题目页面一份，对应 FontDecoder）。
pub struct FontDecoder {
    /// 目标字体的 字形名 -> 哈希
    font_map: HashMap<String, String>,
    /// 目标字体的 哈希 -> 字形名（反查用）
    reverse: HashMap<String, String>,
}

impl FontDecoder {
    /// 从题目页 HTML 提取内嵌字体并构建映射。
    /// 未找到加密样式时返回 `None`（对应"未加密的题目不进行解密"）。
    pub fn from_html(html: &str) -> Option<Self> {
        // <style id="cxSecretStyle">…base64,…'</style>
        let style_start = html.find("cxSecretStyle")?;
        let rest = &html[style_start..];
        let b64_start = rest.find("base64,")? + "base64,".len();
        let tail = &rest[b64_start..];
        // 字体数据到单引号结束（对应正则 base64,([\w\W]+?)'）
        let b64_end = tail.find('\'')?;
        let b64 = &tail[..b64_end];
        let data = B64.decode(b64.trim()).ok()?;
        Self::from_ttf(&data).ok()
    }

    /// 从 TTF 字节构建映射（对应 `cxfont.font2map`）。
    pub fn from_ttf(data: &[u8]) -> Result<Self> {
        let font_map = font2map(data)?;
        let reverse = font_map
            .iter()
            .map(|(name, hash)| (hash.clone(), name.clone()))
            .collect();
        Ok(Self { font_map, reverse })
    }

    /// 解密一段文本（对应 `cxfont.decrypt`）。
    pub fn decode(&self, text: &str) -> String {
        let table = HASH_MAP.get_or_init(load_hash_map);
        let mut out = String::with_capacity(text.len());
        for ch in text.chars() {
            let code_name = format!("uni{:X}", ch as u32);
            if let Some(hash) = self.font_map.get(&code_name) {
                if let Some(orig_name) = table.get(hash).or_else(|| self.reverse.get(hash)) {
                    // 字形名形如 uni4E00 / u1F600
                    if let Some(hex) = orig_name.strip_prefix("uni").or_else(|| orig_name.strip_prefix('u')) {
                        if let Ok(cp) = u32::from_str_radix(hex, 16) {
                            if let Some(orig) = char::from_u32(cp) {
                                out.push(orig);
                                continue;
                            }
                        }
                    }
                }
            }
            out.push(ch);
        }
        // 康熙部首等异体字规整（对应 decrypt 末尾的 translate）
        let table = kx_table();
        out.chars()
            .map(|c| {
                table
                    .iter()
                    .find(|(from, _)| *from == c)
                    .map(|(_, to)| *to)
                    .unwrap_or(c)
            })
            .collect()
    }
}

/// 康熙部首替换表（编译期构造一次）。
fn kx_table() -> &'static [(char, char)] {
    static TABLE: OnceLock<Vec<(char, char)>> = OnceLock::new();
    TABLE.get_or_init(|| {
        KX_RADICALS
            .chars()
            .zip(KX_HANZI.chars())
            .collect::<Vec<_>>()
    })
}

// ---------------- TTF 解析 ----------------

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn at(data: &'a [u8], pos: usize) -> Self {
        Self { data, pos }
    }
    fn u8(&mut self) -> Result<u8> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| CxError::msg("TTF 数据截断"))?;
        self.pos += 1;
        Ok(b)
    }
    fn u16(&mut self) -> Result<u16> {
        let b = self
            .data
            .get(self.pos..self.pos + 2)
            .ok_or_else(|| CxError::msg("TTF 数据截断"))?;
        self.pos += 2;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self
            .data
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| CxError::msg("TTF 数据截断"))?;
        self.pos += 4;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn skip(&mut self, n: usize) {
        self.pos += n;
    }
}

/// 提取字体中所有 `uniXXXX` 字形的哈希（对应 font2map）。
///
/// 只处理简单字形（numberOfContours > 0）：复合字形在原实现里
/// `glyph.coordinates` 不存在、会被 `numberOfContours <= 0` 早退跳过。
pub fn font2map(data: &[u8]) -> Result<HashMap<String, String>> {
    let tables = parse_table_directory(data)?;
    let find = |tag: &[u8; 4]| -> Option<(u32, u32)> {
        tables
            .iter()
            .find(|(t, _, _)| t == tag)
            .map(|(_, off, len)| (*off, *len))
    };
    let head = find(b"head").ok_or_else(|| CxError::msg("TTF 缺少 head 表"))?;
    let maxp = find(b"maxp").ok_or_else(|| CxError::msg("TTF 缺少 maxp 表"))?;
    let loca = find(b"loca").ok_or_else(|| CxError::msg("TTF 缺少 loca 表"))?;
    let glyf = find(b"glyf").ok_or_else(|| CxError::msg("TTF 缺少 glyf 表"))?;

    let num_glyphs = {
        let mut r = Reader::at(data, maxp.0 as usize);
        r.skip(4);
        r.u16()? as usize
    };
    let index_to_loc_format = {
        let mut r = Reader::at(data, head.0 as usize);
        r.skip(50);
        r.i16()?
    };

    // loca 偏移表
    let mut offsets = Vec::with_capacity(num_glyphs + 1);
    {
        let mut r = Reader::at(data, loca.0 as usize);
        for _ in 0..=num_glyphs {
            if index_to_loc_format == 0 {
                offsets.push(r.u16()? as usize * 2);
            } else {
                offsets.push(r.u32()? as usize);
            }
        }
    }

    // 字形名（与 fontTools 的 getGlyphOrder 对齐）
    let names = glyph_order(data, &tables, num_glyphs);

    let mut map = HashMap::new();
    let glyf_start = glyf.0 as usize;
    for (i, name) in names.iter().enumerate() {
        if !name.starts_with("uni") {
            continue;
        }
        let start = glyf_start + offsets[i];
        let end = glyf_start + offsets.get(i + 1).copied().unwrap_or(offsets[i]);
        if end <= start || end > data.len() {
            continue;
        }
        if let Some(hash) = hash_simple_glyph(&data[start..end]) {
            if !hash.is_empty() {
                map.insert(name.clone(), hash);
            }
        }
    }
    Ok(map)
}

/// 计算单个简单字形的哈希（对应 hash_glyph）。
///
/// 拼接规则：按轮廓顺序遍历所有点，每点输出 `x` `y` `(flag & 0x01)` 三个十进制数
/// 直接相连（无分隔），整体取 MD5。坐标为相对前一点的累计值。
fn hash_simple_glyph(glyph: &[u8]) -> Option<String> {
    let mut r = Reader::new(glyph);
    let num_contours = r.i16().ok()?;
    // 复合字形（<0）与空字形（0）不参与映射
    if num_contours <= 0 {
        return None;
    }
    let n = num_contours as usize;
    r.skip(8); // xMin/yMin/xMax/yMax

    let mut end_pts = Vec::with_capacity(n);
    for _ in 0..n {
        end_pts.push(r.u16().ok()? as usize);
    }
    let instruction_len = r.u16().ok()? as usize;
    r.skip(instruction_len);

    let num_points = end_pts.last().copied()? + 1;

    // flags（展开 repeat）
    let mut flags = Vec::with_capacity(num_points);
    while flags.len() < num_points {
        let flag = r.u8().ok()?;
        let repeat = if flag & 0x08 != 0 {
            r.u8().ok()? as usize + 1
        } else {
            1
        };
        for _ in 0..repeat {
            if flags.len() >= num_points {
                break;
            }
            flags.push(flag);
        }
    }

    // x 坐标（相对值）
    let mut xs = Vec::with_capacity(num_points);
    let mut x = 0i32;
    for &flag in &flags {
        if flag & 0x02 != 0 {
            let v = r.u8().ok()? as i32;
            x += if flag & 0x10 != 0 { v } else { -v };
        } else if flag & 0x10 == 0 {
            x += r.i16().ok()? as i32;
        }
        xs.push(x);
    }

    // y 坐标（相对值）
    let mut ys = Vec::with_capacity(num_points);
    let mut y = 0i32;
    for &flag in &flags {
        if flag & 0x04 != 0 {
            let v = r.u8().ok()? as i32;
            y += if flag & 0x20 != 0 { v } else { -v };
        } else if flag & 0x20 == 0 {
            y += r.i16().ok()? as i32;
        }
        ys.push(y);
    }

    // 拼接 pos_bin
    let mut pos_bin = String::with_capacity(num_points * 8);
    let mut last_index = 0usize;
    for &end_point in &end_pts {
        for j in last_index..=end_point.min(num_points - 1) {
            pos_bin.push_str(&xs[j].to_string());
            pos_bin.push_str(&ys[j].to_string());
            pos_bin.push_str(&(flags[j] & 0x01).to_string());
        }
        last_index = end_point + 1;
    }

    let mut hasher = Md5::new();
    hasher.update(pos_bin.as_bytes());
    Some(hex::encode(hasher.finalize()))
}

/// 解析表目录：`tag -> (offset, length)`。
fn parse_table_directory(data: &[u8]) -> Result<Vec<([u8; 4], u32, u32)>> {
    let mut r = Reader::new(data);
    let version = r.u32()?;
    // 0x00010000 (TrueType) / 'true' / 'ttcf' 集合
    if version == 0x74746366 {
        // 'ttcf'：头 = tag(4) + majorVersion(2) + minorVersion(2) + numFonts(4) + offsets[]
        r.skip(4); // major/minor version
        r.u32()?; // numFonts
        let first = r.u32()?; // 第一个字体的表目录偏移
        let mut r2 = Reader::at(data, first as usize);
        r2.u32()?; // version
        let num_tables = r2.u16()? as usize;
        r2.skip(6);
        let mut out = Vec::with_capacity(num_tables);
        for _ in 0..num_tables {
            let tag = [r2.u8()?, r2.u8()?, r2.u8()?, r2.u8()?];
            r2.u32()?; // checksum
            let off = r2.u32()?;
            let len = r2.u32()?;
            out.push((tag, off, len));
        }
        return Ok(out);
    }
    let num_tables = r.u16()? as usize;
    r.skip(6);
    let mut out = Vec::with_capacity(num_tables);
    for _ in 0..num_tables {
        let tag = [r.u8()?, r.u8()?, r.u8()?, r.u8()?];
        r.u32()?; // checksum
        let off = r.u32()?;
        let len = r.u32()?;
        out.push((tag, off, len));
    }
    Ok(out)
}

/// 字形名列表（对齐 fontTools::getGlyphOrder）。
///
/// 1. post 格式 2.0：直接给出名字（Mac 标准名 + 额外 PS 字符串）；
/// 2. 其余情况：从 Unicode cmap 反推（AGL 名或 `uniXXXX`，与 _makeGlyphName 一致）。
fn glyph_order(
    data: &[u8],
    tables: &[([u8; 4], u32, u32)],
    num_glyphs: usize,
) -> Vec<String> {
    let find = |tag: &[u8; 4]| tables.iter().find(|(t, _, _)| t == tag).copied();

    // —— post 2.0 ——
    if let Some((_, off, _len)) = find(b"post") {
        if let Some(names) = post_names(data, off as usize, num_glyphs) {
            return names;
        }
    }
    // —— 从 cmap 推导 ——
    let mut names: Vec<String> = (0..num_glyphs)
        .map(|i| {
            if i == 0 {
                ".notdef".to_string()
            } else {
                format!("glyph{i:05}")
            }
        })
        .collect();

    if let Some((_, off, len)) = find(b"cmap") {
        let reverse = parse_cmap_unicode(data, off as usize, len as usize, num_glyphs);
        // glyphId -> 最小 codepoint（与 fontTools 的 min() 一致）
        let mut use_count: HashMap<String, usize> = HashMap::new();
        for (gid, cp) in reverse {
            if gid >= num_glyphs {
                continue;
            }
            let base = make_glyph_name(cp);
            let n = use_count.entry(base.clone()).or_insert(0);
            *n += 1;
            names[gid] = if *n > 1 {
                format!("{base}.alt{}", *n - 1)
            } else {
                base
            };
        }
    }
    names
}

/// post 表格式 2.0 的字形名（格式 1.0/3.0 返回 None，走 cmap 推导）。
fn post_names(data: &[u8], off: usize, num_glyphs: usize) -> Option<Vec<String>> {
    let mut r = Reader::at(data, off);
    let format = r.u32().ok()?; // 16.16 定点
    if format != 0x00020000 {
        return None;
    }
    r.skip(28); // 其余 post 头字段
    let count = r.u16().ok()? as usize;
    let count = if count > num_glyphs { num_glyphs } else { count };
    let mut indices = Vec::with_capacity(count);
    for _ in 0..count {
        indices.push(r.u16().ok()? as usize);
    }
    let max_index = indices.iter().copied().max().unwrap_or(0);
    // 额外 PS 字符串（Pascal 字符串）
    let extra_count = max_index.saturating_sub(257);
    let mut extra = Vec::with_capacity(extra_count);
    for _ in 0..extra_count {
        let l = r.u8().ok()? as usize;
        let bytes = data.get(r.pos..r.pos + l)?;
        r.skip(l);
        extra.push(String::from_utf8_lossy(bytes).to_string());
    }
    let mut names = vec![String::new(); num_glyphs];
    for (gid, &index) in indices.iter().enumerate() {
        if gid >= num_glyphs {
            break;
        }
        names[gid] = if index > 257 {
            extra.get(index - 258).cloned().unwrap_or_default()
        } else {
            standard_glyph_order().get(index).cloned().unwrap_or_default()
        };
    }
    Some(names)
}

/// 解析 cmap 的 Unicode 子表，返回 `(glyphId, codepoint)`。
fn parse_cmap_unicode(
    data: &[u8],
    off: usize,
    len: usize,
    num_glyphs: usize,
) -> Vec<(usize, u32)> {
    let end = off + len;
    let mut r = Reader::at(data, off);
    if r.u16().is_err() {
        return Vec::new();
    }
    // cmap 头：version(u16) + numTables(u16)
    let Ok(num_tables) = r.u16() else {
        return Vec::new();
    };
    let mut subtables = Vec::new();
    for _ in 0..num_tables {
        let Ok(platform) = r.u16() else { break };
        let Ok(encoding) = r.u16() else { break };
        let Ok(sub_off) = r.u32() else { break };
        // isUnicode()：platform 0，或 platform 3 且 encoding ∈ {0,1,10}
        let is_unicode = platform == 0 || (platform == 3 && [0, 1, 10].contains(&encoding));
        if is_unicode {
            subtables.push(sub_off);
        }
    }

    let mut reverse: HashMap<usize, u32> = HashMap::new();
    for sub_off in subtables {
        let abs = off + sub_off as usize;
        if abs + 4 > end.min(data.len()) {
            continue;
        }
        let mut sr = Reader::at(data, abs);
        let Ok(format) = sr.u16() else { continue };
        let pairs: Vec<(u32, usize)> = match format {
            0 => parse_cmap_format0(data, abs),
            4 => parse_cmap_format4(data, abs),
            6 => parse_cmap_format6(data, abs),
            12 => parse_cmap_format12(data, abs),
            _ => Vec::new(),
        };
        for (cp, gid) in pairs {
            if gid >= num_glyphs {
                continue;
            }
            reverse
                .entry(gid)
                .and_modify(|c| {
                    if cp < *c {
                        *c = cp
                    }
                })
                .or_insert(cp);
        }
    }
    let mut pairs: Vec<(usize, u32)> = reverse.into_iter().collect();
    // 必须按字形 id 升序（fontTools 按 glyphOrder 顺序命名，重复名加 .altN）
    pairs.sort_by_key(|(gid, _)| *gid);
    pairs
}

fn parse_cmap_format0(data: &[u8], off: usize) -> Vec<(u32, usize)> {
    let mut r = Reader::at(data, off);
    if r.u16().is_err() {
        return Vec::new();
    }
    r.skip(4); // length, language
    let mut out = Vec::new();
    for cp in 0..256u32 {
        if let Ok(gid) = r.u8() {
            if gid != 0 {
                out.push((cp, gid as usize));
            }
        }
    }
    out
}

fn parse_cmap_format4(data: &[u8], off: usize) -> Vec<(u32, usize)> {
    let mut r = Reader::at(data, off);
    if r.u16().is_err() {
        return Vec::new();
    }
    let Ok(length) = r.u16() else { return Vec::new() };
    r.skip(2); // language
    let Ok(seg_count_x2) = r.u16() else { return Vec::new() };
    let seg_count = seg_count_x2 as usize / 2;
    r.skip(6); // searchRange, entrySelector, rangeShift

    let mut end_codes = Vec::with_capacity(seg_count);
    for _ in 0..seg_count {
        match r.u16() {
            Ok(v) => end_codes.push(v),
            Err(_) => return Vec::new(),
        }
    }
    r.skip(2); // reservedPad
    let mut start_codes = Vec::with_capacity(seg_count);
    for _ in 0..seg_count {
        match r.u16() {
            Ok(v) => start_codes.push(v),
            Err(_) => return Vec::new(),
        }
    }
    let mut id_deltas = Vec::with_capacity(seg_count);
    for _ in 0..seg_count {
        match r.i16() {
            Ok(v) => id_deltas.push(v),
            Err(_) => return Vec::new(),
        }
    }
    let id_range_offset_pos = r.pos;
    let mut id_range_offsets = Vec::with_capacity(seg_count);
    for _ in 0..seg_count {
        match r.u16() {
            Ok(v) => id_range_offsets.push(v),
            Err(_) => return Vec::new(),
        }
    }

    let _ = length;
    let mut out = Vec::new();
    for i in 0..seg_count {
        let start = start_codes[i] as u32;
        let end = end_codes[i] as u32;
        if start > end {
            continue;
        }
        for cp in start..=end {
            if cp == 0xFFFF {
                continue;
            }
            let gid = if id_range_offsets[i] == 0 {
                (cp as i32 + id_deltas[i] as i32) as u32 & 0xFFFF
            } else {
                // glyphIdArray 索引：idRangeOffset 相对自身位置
                let glyph_index_pos = id_range_offset_pos
                    + i * 2
                    + id_range_offsets[i] as usize
                    + ((cp - start) as usize) * 2;
                match data.get(glyph_index_pos..glyph_index_pos + 2) {
                    Some(b) => {
                        let g = u16::from_be_bytes([b[0], b[1]]) as u32;
                        if g == 0 {
                            0
                        } else {
                            (g as i32 + id_deltas[i] as i32) as u32 & 0xFFFF
                        }
                    }
                    None => 0,
                }
            };
            if gid != 0 {
                out.push((cp, gid as usize));
            }
        }
    }
    out
}

fn parse_cmap_format6(data: &[u8], off: usize) -> Vec<(u32, usize)> {
    let mut r = Reader::at(data, off);
    if r.u16().is_err() {
        return Vec::new();
    }
    r.skip(4); // length, language
    let Ok(first) = r.u16() else { return Vec::new() };
    let Ok(count) = r.u16() else { return Vec::new() };
    let mut out = Vec::new();
    for i in 0..count {
        match r.u16() {
            Ok(gid) => {
                if gid != 0 {
                    out.push((first as u32 + i as u32, gid as usize));
                }
            }
            Err(_) => break,
        }
    }
    out
}

fn parse_cmap_format12(data: &[u8], off: usize) -> Vec<(u32, usize)> {
    let mut r = Reader::at(data, off);
    if r.u16().is_err() {
        return Vec::new();
    }
    r.skip(2); // reserved
    let Ok(length) = r.u32() else { return Vec::new() };
    let _ = length;
    r.skip(4); // language
    let Ok(num_groups) = r.u32() else { return Vec::new() };
    let mut out = Vec::new();
    for _ in 0..num_groups {
        let (Ok(start), Ok(end), Ok(start_gid)) = (r.u32(), r.u32(), r.u32()) else {
            break;
        };
        if end < start || end - start > 0x10FFFF {
            continue;
        }
        for cp in start..=end {
            let gid = start_gid + (cp - start);
            if gid != 0 {
                out.push((cp, gid as usize));
            }
        }
    }
    out
}

/// 字形名（对应 TTFont._makeGlyphName）：AGL 命中用 AGL 名，否则 uniXXXX / uXXXXX。
fn make_glyph_name(cp: u32) -> String {
    if let Some(name) = agl_lookup(cp) {
        return name.to_string();
    }
    if cp <= 0xFFFF {
        format!("uni{cp:04X}")
    } else {
        format!("u{cp:X}")
    }
}

/// Adobe Glyph List（UV2AGL 的 uniXXXX 相关子集）。
///
/// 只收录 `_makeGlyphName` 会命中、且名字不是 `uniXXXX` 的码位（与哈希表一致的
/// 关键集合）。完整 AGL 有 586 项，这里覆盖其中会影响 `uni` 前缀判断的常用项。
fn agl_lookup(cp: u32) -> Option<&'static str> {
    AGL_UV.get(&cp).copied()
}

/// AGL（Unicode → 字形名）子集：覆盖 ASCII/拉丁/希腊/西里尔/标点等非 uniXXXX 命名。
///
/// 用静态数组 + 线性查找（586 项以内，查询量小）。
static AGL_UV: std::sync::LazyLock<HashMap<u32, &'static str>> =
    std::sync::LazyLock::new(|| {
        AGL_PAIRS
            .iter()
            .map(|(cp, name)| (*cp, *name))
            .collect()
    });

/// (codepoint, AGL name) —— 与 fontTools.agl.UV2AGL 完全一致（586 项）。
/// 导出自 fontTools，保证 `_makeGlyphName` 的命名结果逐字节一致。
const AGL_PAIRS: &[(u32, &str)] = &[
    (0x0020, "space"),
    (0x0021, "exclam"),
    (0x0022, "quotedbl"),
    (0x0023, "numbersign"),
    (0x0024, "dollar"),
    (0x0025, "percent"),
    (0x0026, "ampersand"),
    (0x0027, "quotesingle"),
    (0x0028, "parenleft"),
    (0x0029, "parenright"),
    (0x002A, "asterisk"),
    (0x002B, "plus"),
    (0x002C, "comma"),
    (0x002D, "hyphen"),
    (0x002E, "period"),
    (0x002F, "slash"),
    (0x0030, "zero"),
    (0x0031, "one"),
    (0x0032, "two"),
    (0x0033, "three"),
    (0x0034, "four"),
    (0x0035, "five"),
    (0x0036, "six"),
    (0x0037, "seven"),
    (0x0038, "eight"),
    (0x0039, "nine"),
    (0x003A, "colon"),
    (0x003B, "semicolon"),
    (0x003C, "less"),
    (0x003D, "equal"),
    (0x003E, "greater"),
    (0x003F, "question"),
    (0x0040, "at"),
    (0x0041, "A"),
    (0x0042, "B"),
    (0x0043, "C"),
    (0x0044, "D"),
    (0x0045, "E"),
    (0x0046, "F"),
    (0x0047, "G"),
    (0x0048, "H"),
    (0x0049, "I"),
    (0x004A, "J"),
    (0x004B, "K"),
    (0x004C, "L"),
    (0x004D, "M"),
    (0x004E, "N"),
    (0x004F, "O"),
    (0x0050, "P"),
    (0x0051, "Q"),
    (0x0052, "R"),
    (0x0053, "S"),
    (0x0054, "T"),
    (0x0055, "U"),
    (0x0056, "V"),
    (0x0057, "W"),
    (0x0058, "X"),
    (0x0059, "Y"),
    (0x005A, "Z"),
    (0x005B, "bracketleft"),
    (0x005C, "backslash"),
    (0x005D, "bracketright"),
    (0x005E, "asciicircum"),
    (0x005F, "underscore"),
    (0x0060, "grave"),
    (0x0061, "a"),
    (0x0062, "b"),
    (0x0063, "c"),
    (0x0064, "d"),
    (0x0065, "e"),
    (0x0066, "f"),
    (0x0067, "g"),
    (0x0068, "h"),
    (0x0069, "i"),
    (0x006A, "j"),
    (0x006B, "k"),
    (0x006C, "l"),
    (0x006D, "m"),
    (0x006E, "n"),
    (0x006F, "o"),
    (0x0070, "p"),
    (0x0071, "q"),
    (0x0072, "r"),
    (0x0073, "s"),
    (0x0074, "t"),
    (0x0075, "u"),
    (0x0076, "v"),
    (0x0077, "w"),
    (0x0078, "x"),
    (0x0079, "y"),
    (0x007A, "z"),
    (0x007B, "braceleft"),
    (0x007C, "bar"),
    (0x007D, "braceright"),
    (0x007E, "asciitilde"),
    (0x00A1, "exclamdown"),
    (0x00A2, "cent"),
    (0x00A3, "sterling"),
    (0x00A4, "currency"),
    (0x00A5, "yen"),
    (0x00A6, "brokenbar"),
    (0x00A7, "section"),
    (0x00A8, "dieresis"),
    (0x00A9, "copyright"),
    (0x00AA, "ordfeminine"),
    (0x00AB, "guillemotleft"),
    (0x00AC, "logicalnot"),
    (0x00AE, "registered"),
    (0x00AF, "macron"),
    (0x00B0, "degree"),
    (0x00B1, "plusminus"),
    (0x00B4, "acute"),
    (0x00B5, "mu"),
    (0x00B6, "paragraph"),
    (0x00B7, "periodcentered"),
    (0x00B8, "cedilla"),
    (0x00BA, "ordmasculine"),
    (0x00BB, "guillemotright"),
    (0x00BC, "onequarter"),
    (0x00BD, "onehalf"),
    (0x00BE, "threequarters"),
    (0x00BF, "questiondown"),
    (0x00C0, "Agrave"),
    (0x00C1, "Aacute"),
    (0x00C2, "Acircumflex"),
    (0x00C3, "Atilde"),
    (0x00C4, "Adieresis"),
    (0x00C5, "Aring"),
    (0x00C6, "AE"),
    (0x00C7, "Ccedilla"),
    (0x00C8, "Egrave"),
    (0x00C9, "Eacute"),
    (0x00CA, "Ecircumflex"),
    (0x00CB, "Edieresis"),
    (0x00CC, "Igrave"),
    (0x00CD, "Iacute"),
    (0x00CE, "Icircumflex"),
    (0x00CF, "Idieresis"),
    (0x00D0, "Eth"),
    (0x00D1, "Ntilde"),
    (0x00D2, "Ograve"),
    (0x00D3, "Oacute"),
    (0x00D4, "Ocircumflex"),
    (0x00D5, "Otilde"),
    (0x00D6, "Odieresis"),
    (0x00D7, "multiply"),
    (0x00D8, "Oslash"),
    (0x00D9, "Ugrave"),
    (0x00DA, "Uacute"),
    (0x00DB, "Ucircumflex"),
    (0x00DC, "Udieresis"),
    (0x00DD, "Yacute"),
    (0x00DE, "Thorn"),
    (0x00DF, "germandbls"),
    (0x00E0, "agrave"),
    (0x00E1, "aacute"),
    (0x00E2, "acircumflex"),
    (0x00E3, "atilde"),
    (0x00E4, "adieresis"),
    (0x00E5, "aring"),
    (0x00E6, "ae"),
    (0x00E7, "ccedilla"),
    (0x00E8, "egrave"),
    (0x00E9, "eacute"),
    (0x00EA, "ecircumflex"),
    (0x00EB, "edieresis"),
    (0x00EC, "igrave"),
    (0x00ED, "iacute"),
    (0x00EE, "icircumflex"),
    (0x00EF, "idieresis"),
    (0x00F0, "eth"),
    (0x00F1, "ntilde"),
    (0x00F2, "ograve"),
    (0x00F3, "oacute"),
    (0x00F4, "ocircumflex"),
    (0x00F5, "otilde"),
    (0x00F6, "odieresis"),
    (0x00F7, "divide"),
    (0x00F8, "oslash"),
    (0x00F9, "ugrave"),
    (0x00FA, "uacute"),
    (0x00FB, "ucircumflex"),
    (0x00FC, "udieresis"),
    (0x00FD, "yacute"),
    (0x00FE, "thorn"),
    (0x00FF, "ydieresis"),
    (0x0100, "Amacron"),
    (0x0101, "amacron"),
    (0x0102, "Abreve"),
    (0x0103, "abreve"),
    (0x0104, "Aogonek"),
    (0x0105, "aogonek"),
    (0x0106, "Cacute"),
    (0x0107, "cacute"),
    (0x0108, "Ccircumflex"),
    (0x0109, "ccircumflex"),
    (0x010A, "Cdotaccent"),
    (0x010B, "cdotaccent"),
    (0x010C, "Ccaron"),
    (0x010D, "ccaron"),
    (0x010E, "Dcaron"),
    (0x010F, "dcaron"),
    (0x0110, "Dcroat"),
    (0x0111, "dcroat"),
    (0x0112, "Emacron"),
    (0x0113, "emacron"),
    (0x0114, "Ebreve"),
    (0x0115, "ebreve"),
    (0x0116, "Edotaccent"),
    (0x0117, "edotaccent"),
    (0x0118, "Eogonek"),
    (0x0119, "eogonek"),
    (0x011A, "Ecaron"),
    (0x011B, "ecaron"),
    (0x011C, "Gcircumflex"),
    (0x011D, "gcircumflex"),
    (0x011E, "Gbreve"),
    (0x011F, "gbreve"),
    (0x0120, "Gdotaccent"),
    (0x0121, "gdotaccent"),
    (0x0124, "Hcircumflex"),
    (0x0125, "hcircumflex"),
    (0x0126, "Hbar"),
    (0x0127, "hbar"),
    (0x0128, "Itilde"),
    (0x0129, "itilde"),
    (0x012A, "Imacron"),
    (0x012B, "imacron"),
    (0x012C, "Ibreve"),
    (0x012D, "ibreve"),
    (0x012E, "Iogonek"),
    (0x012F, "iogonek"),
    (0x0130, "Idotaccent"),
    (0x0131, "dotlessi"),
    (0x0132, "IJ"),
    (0x0133, "ij"),
    (0x0134, "Jcircumflex"),
    (0x0135, "jcircumflex"),
    (0x0138, "kgreenlandic"),
    (0x0139, "Lacute"),
    (0x013A, "lacute"),
    (0x013D, "Lcaron"),
    (0x013E, "lcaron"),
    (0x013F, "Ldot"),
    (0x0140, "ldot"),
    (0x0141, "Lslash"),
    (0x0142, "lslash"),
    (0x0143, "Nacute"),
    (0x0144, "nacute"),
    (0x0147, "Ncaron"),
    (0x0148, "ncaron"),
    (0x0149, "napostrophe"),
    (0x014A, "Eng"),
    (0x014B, "eng"),
    (0x014C, "Omacron"),
    (0x014D, "omacron"),
    (0x014E, "Obreve"),
    (0x014F, "obreve"),
    (0x0150, "Ohungarumlaut"),
    (0x0151, "ohungarumlaut"),
    (0x0152, "OE"),
    (0x0153, "oe"),
    (0x0154, "Racute"),
    (0x0155, "racute"),
    (0x0158, "Rcaron"),
    (0x0159, "rcaron"),
    (0x015A, "Sacute"),
    (0x015B, "sacute"),
    (0x015C, "Scircumflex"),
    (0x015D, "scircumflex"),
    (0x015E, "Scedilla"),
    (0x015F, "scedilla"),
    (0x0160, "Scaron"),
    (0x0161, "scaron"),
    (0x0164, "Tcaron"),
    (0x0165, "tcaron"),
    (0x0166, "Tbar"),
    (0x0167, "tbar"),
    (0x0168, "Utilde"),
    (0x0169, "utilde"),
    (0x016A, "Umacron"),
    (0x016B, "umacron"),
    (0x016C, "Ubreve"),
    (0x016D, "ubreve"),
    (0x016E, "Uring"),
    (0x016F, "uring"),
    (0x0170, "Uhungarumlaut"),
    (0x0171, "uhungarumlaut"),
    (0x0172, "Uogonek"),
    (0x0173, "uogonek"),
    (0x0174, "Wcircumflex"),
    (0x0175, "wcircumflex"),
    (0x0176, "Ycircumflex"),
    (0x0177, "ycircumflex"),
    (0x0178, "Ydieresis"),
    (0x0179, "Zacute"),
    (0x017A, "zacute"),
    (0x017B, "Zdotaccent"),
    (0x017C, "zdotaccent"),
    (0x017D, "Zcaron"),
    (0x017E, "zcaron"),
    (0x017F, "longs"),
    (0x0192, "florin"),
    (0x01A0, "Ohorn"),
    (0x01A1, "ohorn"),
    (0x01AF, "Uhorn"),
    (0x01B0, "uhorn"),
    (0x01E6, "Gcaron"),
    (0x01E7, "gcaron"),
    (0x01FA, "Aringacute"),
    (0x01FB, "aringacute"),
    (0x01FC, "AEacute"),
    (0x01FD, "aeacute"),
    (0x01FE, "Oslashacute"),
    (0x01FF, "oslashacute"),
    (0x02C6, "circumflex"),
    (0x02C7, "caron"),
    (0x02D8, "breve"),
    (0x02D9, "dotaccent"),
    (0x02DA, "ring"),
    (0x02DB, "ogonek"),
    (0x02DC, "tilde"),
    (0x02DD, "hungarumlaut"),
    (0x0300, "gravecomb"),
    (0x0301, "acutecomb"),
    (0x0303, "tildecomb"),
    (0x0309, "hookabovecomb"),
    (0x0323, "dotbelowcomb"),
    (0x0384, "tonos"),
    (0x0385, "dieresistonos"),
    (0x0386, "Alphatonos"),
    (0x0387, "anoteleia"),
    (0x0388, "Epsilontonos"),
    (0x0389, "Etatonos"),
    (0x038A, "Iotatonos"),
    (0x038C, "Omicrontonos"),
    (0x038E, "Upsilontonos"),
    (0x038F, "Omegatonos"),
    (0x0390, "iotadieresistonos"),
    (0x0391, "Alpha"),
    (0x0392, "Beta"),
    (0x0393, "Gamma"),
    (0x0395, "Epsilon"),
    (0x0396, "Zeta"),
    (0x0397, "Eta"),
    (0x0398, "Theta"),
    (0x0399, "Iota"),
    (0x039A, "Kappa"),
    (0x039B, "Lambda"),
    (0x039C, "Mu"),
    (0x039D, "Nu"),
    (0x039E, "Xi"),
    (0x039F, "Omicron"),
    (0x03A0, "Pi"),
    (0x03A1, "Rho"),
    (0x03A3, "Sigma"),
    (0x03A4, "Tau"),
    (0x03A5, "Upsilon"),
    (0x03A6, "Phi"),
    (0x03A7, "Chi"),
    (0x03A8, "Psi"),
    (0x03AA, "Iotadieresis"),
    (0x03AB, "Upsilondieresis"),
    (0x03AC, "alphatonos"),
    (0x03AD, "epsilontonos"),
    (0x03AE, "etatonos"),
    (0x03AF, "iotatonos"),
    (0x03B0, "upsilondieresistonos"),
    (0x03B1, "alpha"),
    (0x03B2, "beta"),
    (0x03B3, "gamma"),
    (0x03B4, "delta"),
    (0x03B5, "epsilon"),
    (0x03B6, "zeta"),
    (0x03B7, "eta"),
    (0x03B8, "theta"),
    (0x03B9, "iota"),
    (0x03BA, "kappa"),
    (0x03BB, "lambda"),
    (0x03BD, "nu"),
    (0x03BE, "xi"),
    (0x03BF, "omicron"),
    (0x03C0, "pi"),
    (0x03C1, "rho"),
    (0x03C2, "sigma1"),
    (0x03C3, "sigma"),
    (0x03C4, "tau"),
    (0x03C5, "upsilon"),
    (0x03C6, "phi"),
    (0x03C7, "chi"),
    (0x03C8, "psi"),
    (0x03C9, "omega"),
    (0x03CA, "iotadieresis"),
    (0x03CB, "upsilondieresis"),
    (0x03CC, "omicrontonos"),
    (0x03CD, "upsilontonos"),
    (0x03CE, "omegatonos"),
    (0x03D1, "theta1"),
    (0x03D2, "Upsilon1"),
    (0x03D5, "phi1"),
    (0x03D6, "omega1"),
    (0x1E80, "Wgrave"),
    (0x1E81, "wgrave"),
    (0x1E82, "Wacute"),
    (0x1E83, "wacute"),
    (0x1E84, "Wdieresis"),
    (0x1E85, "wdieresis"),
    (0x1EF2, "Ygrave"),
    (0x1EF3, "ygrave"),
    (0x2012, "figuredash"),
    (0x2013, "endash"),
    (0x2014, "emdash"),
    (0x2017, "underscoredbl"),
    (0x2018, "quoteleft"),
    (0x2019, "quoteright"),
    (0x201A, "quotesinglbase"),
    (0x201B, "quotereversed"),
    (0x201C, "quotedblleft"),
    (0x201D, "quotedblright"),
    (0x201E, "quotedblbase"),
    (0x2020, "dagger"),
    (0x2021, "daggerdbl"),
    (0x2022, "bullet"),
    (0x2024, "onedotenleader"),
    (0x2025, "twodotenleader"),
    (0x2026, "ellipsis"),
    (0x2030, "perthousand"),
    (0x2032, "minute"),
    (0x2033, "second"),
    (0x2039, "guilsinglleft"),
    (0x203A, "guilsinglright"),
    (0x203C, "exclamdbl"),
    (0x2044, "fraction"),
    (0x20A1, "colonmonetary"),
    (0x20A3, "franc"),
    (0x20A4, "lira"),
    (0x20A7, "peseta"),
    (0x20AB, "dong"),
    (0x20AC, "Euro"),
    (0x2111, "Ifraktur"),
    (0x2118, "weierstrass"),
    (0x211C, "Rfraktur"),
    (0x211E, "prescription"),
    (0x2122, "trademark"),
    (0x2126, "Omega"),
    (0x212E, "estimated"),
    (0x2135, "aleph"),
    (0x2153, "onethird"),
    (0x2154, "twothirds"),
    (0x215B, "oneeighth"),
    (0x215C, "threeeighths"),
    (0x215D, "fiveeighths"),
    (0x215E, "seveneighths"),
    (0x2190, "arrowleft"),
    (0x2191, "arrowup"),
    (0x2192, "arrowright"),
    (0x2193, "arrowdown"),
    (0x2194, "arrowboth"),
    (0x2195, "arrowupdn"),
    (0x21A8, "arrowupdnbse"),
    (0x21B5, "carriagereturn"),
    (0x21D0, "arrowdblleft"),
    (0x21D1, "arrowdblup"),
    (0x21D2, "arrowdblright"),
    (0x21D3, "arrowdbldown"),
    (0x21D4, "arrowdblboth"),
    (0x2200, "universal"),
    (0x2202, "partialdiff"),
    (0x2203, "existential"),
    (0x2205, "emptyset"),
    (0x2206, "Delta"),
    (0x2207, "gradient"),
    (0x2208, "element"),
    (0x2209, "notelement"),
    (0x220B, "suchthat"),
    (0x220F, "product"),
    (0x2211, "summation"),
    (0x2212, "minus"),
    (0x2217, "asteriskmath"),
    (0x221A, "radical"),
    (0x221D, "proportional"),
    (0x221E, "infinity"),
    (0x221F, "orthogonal"),
    (0x2220, "angle"),
    (0x2227, "logicaland"),
    (0x2228, "logicalor"),
    (0x2229, "intersection"),
    (0x222A, "union"),
    (0x222B, "integral"),
    (0x2234, "therefore"),
    (0x223C, "similar"),
    (0x2245, "congruent"),
    (0x2248, "approxequal"),
    (0x2260, "notequal"),
    (0x2261, "equivalence"),
    (0x2264, "lessequal"),
    (0x2265, "greaterequal"),
    (0x2282, "propersubset"),
    (0x2283, "propersuperset"),
    (0x2284, "notsubset"),
    (0x2286, "reflexsubset"),
    (0x2287, "reflexsuperset"),
    (0x2295, "circleplus"),
    (0x2297, "circlemultiply"),
    (0x22A5, "perpendicular"),
    (0x22C5, "dotmath"),
    (0x2302, "house"),
    (0x2310, "revlogicalnot"),
    (0x2320, "integraltp"),
    (0x2321, "integralbt"),
    (0x2329, "angleleft"),
    (0x232A, "angleright"),
    (0x2500, "SF100000"),
    (0x2502, "SF110000"),
    (0x250C, "SF010000"),
    (0x2510, "SF030000"),
    (0x2514, "SF020000"),
    (0x2518, "SF040000"),
    (0x251C, "SF080000"),
    (0x2524, "SF090000"),
    (0x252C, "SF060000"),
    (0x2534, "SF070000"),
    (0x253C, "SF050000"),
    (0x2550, "SF430000"),
    (0x2551, "SF240000"),
    (0x2552, "SF510000"),
    (0x2553, "SF520000"),
    (0x2554, "SF390000"),
    (0x2555, "SF220000"),
    (0x2556, "SF210000"),
    (0x2557, "SF250000"),
    (0x2558, "SF500000"),
    (0x2559, "SF490000"),
    (0x255A, "SF380000"),
    (0x255B, "SF280000"),
    (0x255C, "SF270000"),
    (0x255D, "SF260000"),
    (0x255E, "SF360000"),
    (0x255F, "SF370000"),
    (0x2560, "SF420000"),
    (0x2561, "SF190000"),
    (0x2562, "SF200000"),
    (0x2563, "SF230000"),
    (0x2564, "SF470000"),
    (0x2565, "SF480000"),
    (0x2566, "SF410000"),
    (0x2567, "SF450000"),
    (0x2568, "SF460000"),
    (0x2569, "SF400000"),
    (0x256A, "SF540000"),
    (0x256B, "SF530000"),
    (0x256C, "SF440000"),
    (0x2580, "upblock"),
    (0x2584, "dnblock"),
    (0x2588, "block"),
    (0x258C, "lfblock"),
    (0x2590, "rtblock"),
    (0x2591, "ltshade"),
    (0x2592, "shade"),
    (0x2593, "dkshade"),
    (0x25A0, "filledbox"),
    (0x25A1, "H22073"),
    (0x25AA, "H18543"),
    (0x25AB, "H18551"),
    (0x25AC, "filledrect"),
    (0x25B2, "triagup"),
    (0x25BA, "triagrt"),
    (0x25BC, "triagdn"),
    (0x25C4, "triaglf"),
    (0x25CA, "lozenge"),
    (0x25CB, "circle"),
    (0x25CF, "H18533"),
    (0x25D8, "invbullet"),
    (0x25D9, "invcircle"),
    (0x25E6, "openbullet"),
    (0x263A, "smileface"),
    (0x263B, "invsmileface"),
    (0x263C, "sun"),
    (0x2640, "female"),
    (0x2642, "male"),
    (0x2660, "spade"),
    (0x2663, "club"),
    (0x2665, "heart"),
    (0x2666, "diamond"),
    (0x266A, "musicalnote"),
    (0x266B, "musicalnotedbl"),
];

/// post 表的 Mac 标准字形名（258 项，standardGlyphOrder）。
fn standard_glyph_order() -> &'static [String] {
    static ORDER: OnceLock<Vec<String>> = OnceLock::new();
    ORDER.get_or_init(|| {
        STANDARD_GLYPH_ORDER
            .split_whitespace()
            .map(|s| s.to_string())
            .collect()
    })
}

const STANDARD_GLYPH_ORDER: &str = ".notdef .null nonmarkingreturn space exclam quotedbl numbersign dollar percent ampersand quotesingle parenleft parenright asterisk plus comma hyphen period slash zero one two three four five six seven eight nine colon semicolon less equal greater question at A B C D E F G H I J K L M N O P Q R S T U V W X Y Z bracketleft backslash bracketright asciicircum underscore grave a b c d e f g h i j k l m n o p q r s t u v w x y z braceleft bar braceright asciitilde Adieresis Aring Ccedilla Eacute Ntilde Odieresis Udieresis aacute agrave acircumflex adieresis atilde aring ccedilla eacute egrave ecircumflex edieresis iacute igrave icircumflex idieresis ntilde oacute ograve ocircumflex odieresis otilde uacute ugrave ucircumflex udieresis dagger degree cent sterling section bullet paragraph germandbls registered copyright trademark acute dieresis notequal AE Oslash infinity plusminus lessequal greaterequal yen mu partialdiff summation product pi integral ordfeminine ordmasculine Omega ae oslash questiondown exclamdown logicalnot radical florin approxequal Delta guillemotleft guillemotright ellipsis nonbreakingspace Agrave Atilde Otilde OE oe endash emdash quotedblleft quotedblright quoteleft quoteright divide lozenge ydieresis Ydieresis fraction currency guilsinglleft guilsinglright fi fl daggerdbl periodcentered quotesinglbase quotedblbase perthousand Acircumflex Ecircumflex Aacute Edieresis Egrave Iacute Icircumflex Idieresis Igrave Oacute Ocircumflex apple Ograve Uacute Ucircumflex Ugrave dotlessi circumflex tilde macron breve dotaccent ring cedilla hungarumlaut ogonek caron Lslash lslash Scaron scaron Zcaron zcaron brokenbar Eth eth Yacute yacute Thorn thorn minus multiply onesuperior twosuperior threesuperior onehalf onequarter threequarters franc Gbreve gbreve Idotaccent Scedilla scedilla Cacute cacute Ccaron ccaron dcroat";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_standard_glyph_order_len() {
        assert_eq!(standard_glyph_order().len(), 258);
        assert_eq!(standard_glyph_order()[0], ".notdef");
        assert_eq!(standard_glyph_order()[257], "dcroat");
    }

    #[test]
    fn test_kx_table_pairs() {
        let t = kx_table();
        assert_eq!(t.len(), KX_RADICALS.chars().count());
        assert_eq!(KX_RADICALS.chars().count(), KX_HANZI.chars().count());
    }

    #[test]
    fn test_hash_table_loaded() {
        let table = HASH_MAP.get_or_init(load_hash_map);
        assert!(table.len() > 20000, "字形哈希表应已内嵌");
    }
}

#[cfg(test)]
mod cross_tests {
    use super::*;

    /// 与 fontTools 生成的参考哈希逐条比对（字体文件路径由环境变量传入）。
    /// 运行：CXFONT_REF_FONT=<ttf> CXFONT_REF_JSON=<json> cargo test cross_validate -- --nocapture
    #[test]
    fn cross_validate_with_fonttools() {
        let Ok(font_path) = std::env::var("CXFONT_REF_FONT") else {
            eprintln!("skip: 未设置 CXFONT_REF_FONT");
            return;
        };
        let Ok(json_path) = std::env::var("CXFONT_REF_JSON") else {
            eprintln!("skip: 未设置 CXFONT_REF_JSON");
            return;
        };
        let data = std::fs::read(&font_path).expect("读取字体失败");
        let ref_raw = std::fs::read_to_string(&json_path).expect("读取参考哈希失败");
        let reference: HashMap<String, String> =
            serde_json::from_str(&ref_raw).expect("参考哈希 JSON 解析失败");

        let ours = font2map(&data).expect("font2map 失败");
        let mut missing = Vec::new();
        let mut mismatch = Vec::new();
        for (name, hash) in &reference {
            match ours.get(name) {
                None => missing.push(name.clone()),
                Some(h) if h != hash => mismatch.push((name.clone(), hash.clone(), h.clone())),
                _ => {}
            }
        }
        eprintln!(
            "参考 {} 条，我方 {} 条，缺失 {}，不一致 {}",
            reference.len(),
            ours.len(),
            missing.len(),
            mismatch.len()
        );
        for n in missing.iter().take(10) {
            eprintln!("缺失: {n}");
        }
        for (n, e, g) in mismatch.iter().take(10) {
            eprintln!("不一致: {n} 期望 {e} 实际 {g}");
        }
        assert!(missing.is_empty(), "有 {} 个字形缺失", missing.len());
        assert!(mismatch.is_empty(), "有 {} 个字形哈希不一致", mismatch.len());
    }
}
