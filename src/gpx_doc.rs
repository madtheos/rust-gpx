// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (C) 2026 Mathews Sunny
//
// This program is free software: you can redistribute it and/or modify
// it under the terms of the GNU Affero General Public License as published by
// the Free Software Foundation, version 3 of the License.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU Affero General Public License for more details.
//
// You should have received a copy of the GNU Affero General Public License
// along with this program.  If not, see <https://www.gnu.org/licenses/>.

use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use quick_xml::events::{BytesCData, BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::escape::{resolve_predefined_entity, unescape};
use quick_xml::{Reader, Writer};

#[derive(Debug, Clone)]
pub enum GpxError {
    Io(String),
    Xml(String),
    InvalidGpx(String),
    InvalidSplit(String),
    WouldOverwriteOriginal,
}

impl std::fmt::Display for GpxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GpxError::Io(e) => write!(f, "I/O error: {e}"),
            GpxError::Xml(e) => write!(f, "XML parse/write error: {e}"),
            GpxError::InvalidGpx(e) => write!(f, "Invalid GPX structure: {e}"),
            GpxError::InvalidSplit(e) => write!(f, "Cannot split track: {e}"),
            GpxError::WouldOverwriteOriginal => {
                write!(
                    f,
                    "Refusing to overwrite the original GPX file. Please choose a different output path."
                )
            }
        }
    }
}

impl std::error::Error for GpxError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlDeclInfo {
    pub version: String,
    pub encoding: Option<String>,
    pub standalone: Option<String>,
}

impl Default for XmlDeclInfo {
    fn default() -> Self {
        Self {
            version: "1.0".to_string(),
            encoding: Some("UTF-8".to_string()),
            standalone: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
    CData(String),
    Comment(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

impl XmlElement {
    pub fn local_name(&self) -> &str {
        local_name(&self.name)
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn child_elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|n| match n {
            XmlNode::Element(el) => Some(el),
            _ => None,
        })
    }

    pub fn first_child_element(&self, name: &str) -> Option<&XmlElement> {
        self.child_elements().find(|el| el.local_name() == name)
    }

    pub fn text_content(&self) -> Option<String> {
        let mut buf = String::new();
        let mut any = false;
        for child in &self.children {
            match child {
                XmlNode::Text(t) | XmlNode::CData(t) => {
                    buf.push_str(t);
                    any = true;
                }
                _ => {}
            }
        }
        if any { Some(buf) } else { None }
    }

    pub fn set_or_insert_child_text(&mut self, tag: &str, value: &str) {
        for child in &mut self.children {
            if let XmlNode::Element(el) = child
                && el.local_name() == tag
            {
                el.children = vec![XmlNode::Text(value.to_string())];
                return;
            }
        }
        let new_el = XmlElement {
            name: tag.to_string(),
            attributes: Vec::new(),
            children: vec![XmlNode::Text(value.to_string())],
        };
        // Insert near the top (before trkseg/trkpt if present)
        let insert_pos = self
            .children
            .iter()
            .position(|n| matches!(n, XmlNode::Element(el) if el.local_name() == "trkseg" || el.local_name() == "trkpt"))
            .unwrap_or(self.children.len());
        self.children.insert(insert_pos, XmlNode::Element(new_el));
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpxDocument {
    pub decl: XmlDeclInfo,
    pub prolog_comments: Vec<String>,
    pub root: XmlElement,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoBounds {
    pub min_lat: f64,
    pub max_lat: f64,
    pub min_lon: f64,
    pub max_lon: f64,
}

impl GeoBounds {
    pub fn from_point(lat: f64, lon: f64) -> Self {
        Self {
            min_lat: lat,
            max_lat: lat,
            min_lon: lon,
            max_lon: lon,
        }
    }

    pub fn extend(&mut self, lat: f64, lon: f64) {
        self.min_lat = self.min_lat.min(lat);
        self.max_lat = self.max_lat.max(lat);
        self.min_lon = self.min_lon.min(lon);
        self.max_lon = self.max_lon.max(lon);
    }

    pub fn merge(&mut self, other: &GeoBounds) {
        self.min_lat = self.min_lat.min(other.min_lat);
        self.max_lat = self.max_lat.max(other.max_lat);
        self.min_lon = self.min_lon.min(other.min_lon);
        self.max_lon = self.max_lon.max(other.max_lon);
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct MetadataSummary {
    pub name: Option<String>,
    pub desc: Option<String>,
    pub author: Option<String>,
    pub time: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct WaypointSummary {
    pub lat: f64,
    pub lon: f64,
    pub name: Option<String>,
    pub ele: Option<f64>,
    pub desc: Option<String>,
    pub sym: Option<String>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct RouteSummary {
    pub name: Option<String>,
    pub points: Vec<(f64, f64)>,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct TrackNode {
    pub global_index: usize,
    pub seg_index: usize,
    pub point_index_in_seg: usize,
    pub lat: f64,
    pub lon: f64,
    pub ele: Option<f64>,
    pub time: Option<DateTime<Utc>>,
    pub time_raw: Option<String>,
    pub cum_distance_m: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct SegmentSummary {
    pub xml_child_index: usize,
    pub point_count: usize,
    pub distance_m: f64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, Default)]
pub struct TrackStats {
    pub point_count: usize,
    pub segment_count: usize,
    pub distance_m: f64,
    pub min_ele_m: Option<f64>,
    pub max_ele_m: Option<f64>,
    pub ele_gain_m: Option<f64>,
    pub ele_loss_m: Option<f64>,
    pub start_time: Option<DateTime<Utc>>,
    pub end_time: Option<DateTime<Utc>>,
    pub duration_secs: Option<i64>,
    pub bounds: Option<GeoBounds>,
}

#[derive(Debug, Clone)]
pub struct TrackSummary {
    pub xml_child_index: usize,
    pub name: Option<String>,
    pub segments: Vec<SegmentSummary>,
    pub nodes: Vec<TrackNode>,
    pub stats: TrackStats,
}

#[derive(Debug, Clone, Default)]
pub struct OtherDataCounts {
    pub has_metadata: bool,
    pub waypoint_count: usize,
    pub route_count: usize,
    pub total_track_count: usize,
    pub has_top_extensions: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct GpxSummary {
    pub creator: Option<String>,
    pub version: Option<String>,
    pub metadata: Option<MetadataSummary>,
    pub waypoints: Vec<WaypointSummary>,
    pub routes: Vec<RouteSummary>,
    pub tracks: Vec<TrackSummary>,
    pub other_data: OtherDataCounts,
    pub overall_bounds: Option<GeoBounds>,
}

#[derive(Debug, Clone)]
pub struct SplitOptions {
    pub include_split_node_in_both: bool,
    pub part1_track_name: Option<String>,
    pub part2_track_name: Option<String>,
}

impl Default for SplitOptions {
    fn default() -> Self {
        Self {
            include_split_node_in_both: true,
            part1_track_name: None,
            part2_track_name: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SplitResult {
    pub part1_doc: GpxDocument,
    pub part2_doc: GpxDocument,
    pub part1_stats: TrackStats,
    pub part2_stats: TrackStats,
}

pub fn local_name(name: &str) -> &str {
    match name.rsplit_once(':') {
        Some((_, local)) => local,
        None => name,
    }
}

pub fn haversine_distance_m(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_000.0;
    let d_lat = (lat2 - lat1).to_radians();
    let d_lon = (lon2 - lon1).to_radians();
    let lat1_rad = lat1.to_radians();
    let lat2_rad = lat2.to_radians();

    let a = (d_lat / 2.0).sin().powi(2)
        + lat1_rad.cos() * lat2_rad.cos() * (d_lon / 2.0).sin().powi(2);
    let c = 2.0 * a.sqrt().atan2((1.0 - a).sqrt());
    EARTH_RADIUS_M * c
}

impl GpxDocument {
    pub fn from_file(path: &Path) -> Result<Self, GpxError> {
        let content = fs::read_to_string(path).map_err(|e| GpxError::Io(e.to_string()))?;
        Self::from_str(&content)
    }

    pub fn from_str(raw: &str) -> Result<Self, GpxError> {
        let xml = raw.trim_start_matches('\u{feff}');
        let mut reader = Reader::from_str(xml);
        reader.config_mut().trim_text(false);

        let mut decl = XmlDeclInfo::default();
        let mut prolog_comments = Vec::new();
        let mut stack: Vec<XmlElement> = Vec::new();
        let mut root: Option<XmlElement> = None;

        loop {
            match reader.read_event() {
                Ok(Event::Decl(e)) => {
                    let version = e
                        .version()
                        .map_err(|err| GpxError::Xml(err.to_string()))?
                        .into_owned();
                    let encoding = match e.encoding() {
                        Some(res) => Some(res.map_err(|err| GpxError::Xml(err.to_string()))?.into_owned()),
                        None => None,
                    };
                    let standalone = match e.standalone() {
                        Some(res) => Some(res.map_err(|err| GpxError::Xml(err.to_string()))?.into_owned()),
                        None => None,
                    };
                    decl = XmlDeclInfo {
                        version,
                        encoding,
                        standalone,
                    };
                }
                Ok(Event::Start(e)) => {
                    let elem = build_start_element(&e)?;
                    stack.push(elem);
                }
                Ok(Event::Empty(e)) => {
                    let elem = build_start_element(&e)?;
                    attach_element(elem, &mut stack, &mut root)?;
                }
                Ok(Event::End(e)) => {
                    let end_name = e.name().as_ref().to_owned();
                    let mut elem = stack.pop().ok_or_else(|| {
                        GpxError::Xml(format!("Unexpected closing tag </{end_name}>"))
                    })?;
                    if elem.name != end_name {
                        return Err(GpxError::Xml(format!(
                            "Mismatched closing tag: expected </{}>, found </{end_name}>",
                            elem.name
                        )));
                    }
                    clean_formatting_whitespace(&mut elem);
                    attach_element(elem, &mut stack, &mut root)?;
                }
                Ok(Event::Text(e)) => {
                    let raw_text = e.xml10_content();
                    let text = unescape(&raw_text)
                        .map_err(|err| GpxError::Xml(err.to_string()))?
                        .into_owned();
                    if let Some(parent) = stack.last_mut() {
                        if !text.is_empty() {
                            push_text_merged(&mut parent.children, &text);
                        }
                    } else if !text.trim().is_empty() {
                        return Err(GpxError::Xml(
                            "Unexpected non-whitespace text outside root element".to_string(),
                        ));
                    }
                }
                Ok(Event::GeneralRef(e)) => {
                    let resolved = if let Some(ch) = e
                        .resolve_char_ref()
                        .map_err(|err| GpxError::Xml(err.to_string()))?
                    {
                        ch.to_string()
                    } else if let Some(entity) = resolve_predefined_entity(e.as_ref()) {
                        entity.to_string()
                    } else {
                        format!("&{};", e.as_ref())
                    };
                    if let Some(parent) = stack.last_mut() {
                        push_text_merged(&mut parent.children, &resolved);
                    }
                }
                Ok(Event::CData(e)) => {
                    let text = e.xml10_content().into_owned();
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::CData(text));
                    }
                }
                Ok(Event::Comment(e)) => {
                    let text = e.xml10_content().into_owned();
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(XmlNode::Comment(text));
                    } else if root.is_none() {
                        prolog_comments.push(text);
                    }
                }
                Ok(Event::PI(_)) | Ok(Event::DocType(_)) => {}
                Ok(Event::Eof) => break,
                Err(err) => return Err(GpxError::Xml(err.to_string())),
            }
        }

        if !stack.is_empty() {
            return Err(GpxError::Xml("Unclosed XML elements at end of file".to_string()));
        }

        let root = root.ok_or_else(|| GpxError::InvalidGpx("Empty XML document".to_string()))?;
        if root.local_name() != "gpx" {
            return Err(GpxError::InvalidGpx(format!(
                "Expected root element <gpx>, found <{}>",
                root.name
            )));
        }

        Ok(Self {
            decl,
            prolog_comments,
            root,
        })
    }

    pub fn to_xml_string(&self) -> Result<String, GpxError> {
        let mut writer = Writer::new_with_indent(Vec::new(), b' ', 2);
        let decl = BytesDecl::new(
            self.decl.version.as_str(),
            self.decl.encoding.as_deref(),
            self.decl.standalone.as_deref(),
        );
        writer
            .write_event(Event::Decl(decl))
            .map_err(|e| GpxError::Xml(e.to_string()))?;

        for comment in &self.prolog_comments {
            writer
                .write_event(Event::Comment(BytesText::from_escaped(comment.as_str())))
                .map_err(|e| GpxError::Xml(e.to_string()))?;
        }

        write_element(&mut writer, &self.root)?;
        let bytes = writer.into_inner();
        let mut out = String::from_utf8(bytes).map_err(|e| GpxError::Xml(e.to_string()))?;
        if !out.ends_with('\n') {
            out.push('\n');
        }
        Ok(out)
    }

    pub fn summarize(&self) -> GpxSummary {
        let creator = self.root.attr("creator").map(str::to_string);
        let version = self.root.attr("version").map(str::to_string);

        let mut metadata = None;
        let mut waypoints = Vec::new();
        let mut routes = Vec::new();
        let mut tracks = Vec::new();
        let mut has_top_extensions = false;
        let mut overall_bounds: Option<GeoBounds> = None;

        for (idx, node) in self.root.children.iter().enumerate() {
            let XmlNode::Element(el) = node else {
                continue;
            };
            match el.local_name() {
                "metadata" => {
                    let name = el.first_child_element("name").and_then(XmlElement::text_content);
                    let desc = el.first_child_element("desc").and_then(XmlElement::text_content);
                    let author = el
                        .first_child_element("author")
                        .and_then(|a| a.first_child_element("name"))
                        .and_then(XmlElement::text_content);
                    let time = el.first_child_element("time").and_then(XmlElement::text_content);
                    metadata = Some(MetadataSummary {
                        name,
                        desc,
                        author,
                        time,
                    });
                }
                "wpt" => {
                    if let Some((lat, lon)) = parse_lat_lon(el) {
                        extend_bounds(&mut overall_bounds, lat, lon);
                        let name = el.first_child_element("name").and_then(XmlElement::text_content);
                        let ele = el
                            .first_child_element("ele")
                            .and_then(XmlElement::text_content)
                            .and_then(|s| s.trim().parse::<f64>().ok());
                        let desc = el.first_child_element("desc").and_then(XmlElement::text_content);
                        let sym = el.first_child_element("sym").and_then(XmlElement::text_content);
                        waypoints.push(WaypointSummary {
                            lat,
                            lon,
                            name,
                            ele,
                            desc,
                            sym,
                        });
                    }
                }
                "rte" => {
                    let name = el.first_child_element("name").and_then(XmlElement::text_content);
                    let mut points = Vec::new();
                    for child in el.child_elements() {
                        if child.local_name() == "rtept"
                            && let Some((lat, lon)) = parse_lat_lon(child)
                        {
                            extend_bounds(&mut overall_bounds, lat, lon);
                            points.push((lat, lon));
                        }
                    }
                    routes.push(RouteSummary { name, points });
                }
                "trk" => {
                    let trk_summary = summarize_track(idx, el);
                    if let Some(b) = trk_summary.stats.bounds {
                        match &mut overall_bounds {
                            Some(existing) => existing.merge(&b),
                            None => overall_bounds = Some(b),
                        }
                    }
                    tracks.push(trk_summary);
                }
                "extensions" => {
                    has_top_extensions = true;
                }
                _ => {}
            }
        }

        let other_data = OtherDataCounts {
            has_metadata: metadata.is_some(),
            waypoint_count: waypoints.len(),
            route_count: routes.len(),
            total_track_count: tracks.len(),
            has_top_extensions,
        };

        GpxSummary {
            creator,
            version,
            metadata,
            waypoints,
            routes,
            tracks,
            other_data,
            overall_bounds,
        }
    }

    pub fn valid_split_range(node_count: usize, include_split_node_in_both: bool) -> Option<(usize, usize)> {
        if include_split_node_in_both {
            if node_count >= 3 {
                Some((1, node_count - 2))
            } else {
                None
            }
        } else if node_count >= 4 {
            Some((1, node_count - 3))
        } else {
            None
        }
    }

    pub fn split_track(
        &self,
        track_idx: usize,
        split_node_idx: usize,
        options: &SplitOptions,
    ) -> Result<SplitResult, GpxError> {
        let summary = self.summarize();
        let track = summary
            .tracks
            .get(track_idx)
            .ok_or_else(|| GpxError::InvalidSplit("Selected track does not exist".to_string()))?;

        let node_count = track.nodes.len();
        let Some((min_idx, max_idx)) =
            Self::valid_split_range(node_count, options.include_split_node_in_both)
        else {
            return Err(GpxError::InvalidSplit(format!(
                "Track only has {node_count} point(s); need at least {} points to split into two valid tracks.",
                if options.include_split_node_in_both { 3 } else { 4 }
            )));
        };

        if split_node_idx < min_idx || split_node_idx > max_idx {
            return Err(GpxError::InvalidSplit(format!(
                "Split node #{} must be between #{} and #{} so both tracks have at least 2 points.",
                split_node_idx + 1,
                min_idx + 1,
                max_idx + 1
            )));
        }

        let split_node = &track.nodes[split_node_idx];
        let target_seg_xml_idx = track.segments[split_node.seg_index].xml_child_index;
        let split_pt_in_seg = split_node.point_index_in_seg;

        let mut part1_doc = self.clone();
        let mut part2_doc = self.clone();

        if let Some(XmlNode::Element(trk1)) = part1_doc.root.children.get_mut(track.xml_child_index) {
            split_track_element_part1(trk1, target_seg_xml_idx, split_pt_in_seg);
            if let Some(name) = options
                .part1_track_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                trk1.set_or_insert_child_text("name", name);
            }
        }

        if let Some(XmlNode::Element(trk2)) = part2_doc.root.children.get_mut(track.xml_child_index) {
            let start_pt = if options.include_split_node_in_both {
                split_pt_in_seg
            } else {
                split_pt_in_seg + 1
            };
            split_track_element_part2(trk2, target_seg_xml_idx, start_pt);
            if let Some(name) = options
                .part2_track_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                trk2.set_or_insert_child_text("name", name);
            }
        }

        let p1_summary = part1_doc.summarize();
        let p2_summary = part2_doc.summarize();
        let part1_stats = p1_summary
            .tracks
            .get(track_idx)
            .map(|t| t.stats.clone())
            .unwrap_or_default();
        let part2_stats = p2_summary
            .tracks
            .get(track_idx)
            .map(|t| t.stats.clone())
            .unwrap_or_default();

        Ok(SplitResult {
            part1_doc,
            part2_doc,
            part1_stats,
            part2_stats,
        })
    }
}

pub fn save_gpx_excluding_original(
    doc: &GpxDocument,
    target_path: &Path,
    original_path: Option<&Path>,
) -> Result<(), GpxError> {
    if let Some(orig) = original_path
        && paths_refer_to_same_file(target_path, orig)
    {
        return Err(GpxError::WouldOverwriteOriginal);
    }

    let xml = doc.to_xml_string()?;
    fs::write(target_path, xml.as_bytes()).map_err(|e| GpxError::Io(e.to_string()))
}

pub fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        return ca == cb;
    }
    if let (Some(pa), Some(na), Some(pb), Some(nb)) =
        (a.parent(), a.file_name(), b.parent(), b.file_name())
        && let (Ok(cpa), Ok(cpb)) = (fs::canonicalize(pa), fs::canonicalize(pb))
    {
        return cpa == cpb && na == nb;
    }
    false
}

fn split_track_element_part1(
    trk: &mut XmlElement,
    target_seg_xml_idx: usize,
    last_pt_inclusive: usize,
) {
    let mut new_children = Vec::with_capacity(trk.children.len());
    for (idx, child) in trk.children.iter().enumerate() {
        match child {
            XmlNode::Element(el) if el.local_name() == "trkseg" => {
                if idx < target_seg_xml_idx {
                    new_children.push(XmlNode::Element(el.clone()));
                } else if idx == target_seg_xml_idx {
                    let mut seg = el.clone();
                    let mut pt_counter = 0usize;
                    seg.children.retain(|seg_child| match seg_child {
                        XmlNode::Element(pt) if pt.local_name() == "trkpt" => {
                            let keep = pt_counter <= last_pt_inclusive;
                            pt_counter += 1;
                            keep
                        }
                        _ => true,
                    });
                    new_children.push(XmlNode::Element(seg));
                }
            }
            other => new_children.push(other.clone()),
        }
    }
    trk.children = new_children;
}

fn split_track_element_part2(
    trk: &mut XmlElement,
    target_seg_xml_idx: usize,
    first_pt_inclusive: usize,
) {
    let mut new_children = Vec::with_capacity(trk.children.len());
    for (idx, child) in trk.children.iter().enumerate() {
        match child {
            XmlNode::Element(el) if el.local_name() == "trkseg" => {
                if idx == target_seg_xml_idx {
                    let mut seg = el.clone();
                    let mut pt_counter = 0usize;
                    let mut kept_pts = 0usize;
                    seg.children.retain(|seg_child| match seg_child {
                        XmlNode::Element(pt) if pt.local_name() == "trkpt" => {
                            let keep = pt_counter >= first_pt_inclusive;
                            pt_counter += 1;
                            if keep {
                                kept_pts += 1;
                            }
                            keep
                        }
                        _ => true,
                    });
                    if kept_pts > 0 {
                        new_children.push(XmlNode::Element(seg));
                    }
                } else if idx > target_seg_xml_idx {
                    new_children.push(XmlNode::Element(el.clone()));
                }
            }
            other => new_children.push(other.clone()),
        }
    }
    trk.children = new_children;
}

fn summarize_track(xml_child_index: usize, trk: &XmlElement) -> TrackSummary {
    let name = trk.first_child_element("name").and_then(XmlElement::text_content);
    let mut segments = Vec::new();
    let mut nodes = Vec::new();
    let mut cum_distance_m = 0.0f64;

    let mut min_ele: Option<f64> = None;
    let mut max_ele: Option<f64> = None;
    let mut ele_gain = 0.0f64;
    let mut ele_loss = 0.0f64;
    let mut has_ele = false;
    let mut prev_ele: Option<f64> = None;

    let mut start_time: Option<DateTime<Utc>> = None;
    let mut end_time: Option<DateTime<Utc>> = None;
    let mut bounds: Option<GeoBounds> = None;

    for (seg_xml_idx, child) in trk.children.iter().enumerate() {
        let XmlNode::Element(seg) = child else {
            continue;
        };
        if seg.local_name() != "trkseg" {
            continue;
        }

        let seg_index = segments.len();
        let mut seg_point_count = 0usize;
        let mut seg_distance_m = 0.0f64;
        let mut prev_pt: Option<(f64, f64)> = None;

        for pt_child in &seg.children {
            let XmlNode::Element(pt) = pt_child else {
                continue;
            };
            if pt.local_name() != "trkpt" {
                continue;
            }
            let Some((lat, lon)) = parse_lat_lon(pt) else {
                continue;
            };

            if let Some((plat, plon)) = prev_pt {
                let d = haversine_distance_m(plat, plon, lat, lon);
                seg_distance_m += d;
                cum_distance_m += d;
            }
            prev_pt = Some((lat, lon));
            extend_bounds(&mut bounds, lat, lon);

            let ele = pt
                .first_child_element("ele")
                .and_then(XmlElement::text_content)
                .and_then(|s| s.trim().parse::<f64>().ok());

            if let Some(e) = ele {
                has_ele = true;
                min_ele = Some(min_ele.map_or(e, |m| m.min(e)));
                max_ele = Some(max_ele.map_or(e, |m| m.max(e)));
                if let Some(pe) = prev_ele {
                    let diff = e - pe;
                    if diff > 0.0 {
                        ele_gain += diff;
                    } else {
                        ele_loss += -diff;
                    }
                }
                prev_ele = Some(e);
            }

            let time_raw = pt
                .first_child_element("time")
                .and_then(XmlElement::text_content)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let time = time_raw
                .as_deref()
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc));

            if let Some(t) = time {
                if start_time.is_none() {
                    start_time = Some(t);
                }
                end_time = Some(t);
            }

            let global_index = nodes.len();
            nodes.push(TrackNode {
                global_index,
                seg_index,
                point_index_in_seg: seg_point_count,
                lat,
                lon,
                ele,
                time,
                time_raw,
                cum_distance_m,
            });
            seg_point_count += 1;
        }

        segments.push(SegmentSummary {
            xml_child_index: seg_xml_idx,
            point_count: seg_point_count,
            distance_m: seg_distance_m,
        });
    }

    let duration_secs = match (start_time, end_time) {
        (Some(s), Some(e)) => Some((e - s).num_seconds().max(0)),
        _ => None,
    };

    let stats = TrackStats {
        point_count: nodes.len(),
        segment_count: segments.len(),
        distance_m: cum_distance_m,
        min_ele_m: min_ele,
        max_ele_m: max_ele,
        ele_gain_m: has_ele.then_some(ele_gain),
        ele_loss_m: has_ele.then_some(ele_loss),
        start_time,
        end_time,
        duration_secs,
        bounds,
    };

    TrackSummary {
        xml_child_index,
        name,
        segments,
        nodes,
        stats,
    }
}

fn parse_lat_lon(el: &XmlElement) -> Option<(f64, f64)> {
    let lat = el.attr("lat")?.trim().parse::<f64>().ok()?;
    let lon = el.attr("lon")?.trim().parse::<f64>().ok()?;
    if lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon) {
        Some((lat, lon))
    } else {
        None
    }
}

fn extend_bounds(bounds: &mut Option<GeoBounds>, lat: f64, lon: f64) {
    match bounds {
        Some(b) => b.extend(lat, lon),
        None => *bounds = Some(GeoBounds::from_point(lat, lon)),
    }
}

fn build_start_element(e: &BytesStart<'_>) -> Result<XmlElement, GpxError> {
    let name = e.name().as_ref().to_owned();
    let mut attributes = Vec::new();
    for attr_res in e.attributes() {
        let attr = attr_res.map_err(|err| GpxError::Xml(err.to_string()))?;
        let key = attr.key.as_ref().to_owned();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Explicit1_0)
            .map_err(|err| GpxError::Xml(err.to_string()))?
            .into_owned();
        attributes.push((key, val));
    }
    Ok(XmlElement {
        name,
        attributes,
        children: Vec::new(),
    })
}

fn attach_element(
    elem: XmlElement,
    stack: &mut Vec<XmlElement>,
    root: &mut Option<XmlElement>,
) -> Result<(), GpxError> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(XmlNode::Element(elem));
    } else if root.is_none() {
        *root = Some(elem);
    } else {
        return Err(GpxError::Xml("Multiple root XML elements found".to_string()));
    }
    Ok(())
}

fn push_text_merged(children: &mut Vec<XmlNode>, text: &str) {
    if let Some(XmlNode::Text(existing)) = children.last_mut() {
        existing.push_str(text);
    } else {
        children.push(XmlNode::Text(text.to_string()));
    }
}

fn clean_formatting_whitespace(elem: &mut XmlElement) {
    let has_child_elements = elem
        .children
        .iter()
        .any(|n| matches!(n, XmlNode::Element(_)));
    if has_child_elements {
        elem.children.retain(|n| match n {
            XmlNode::Text(t) => !t.trim().is_empty(),
            _ => true,
        });
    }
}

fn write_element<W: std::io::Write>(writer: &mut Writer<W>, elem: &XmlElement) -> Result<(), GpxError> {
    let mut start = BytesStart::new(elem.name.as_str());
    for (k, v) in &elem.attributes {
        start.push_attribute((k.as_str(), v.as_str()));
    }

    if elem.children.is_empty() {
        writer
            .write_event(Event::Empty(start))
            .map_err(|e| GpxError::Xml(e.to_string()))?;
        return Ok(());
    }

    writer
        .write_event(Event::Start(start))
        .map_err(|e| GpxError::Xml(e.to_string()))?;

    for child in &elem.children {
        match child {
            XmlNode::Element(sub) => write_element(writer, sub)?,
            XmlNode::Text(text) => {
                writer
                    .write_event(Event::Text(BytesText::new(text.as_str())))
                    .map_err(|e| GpxError::Xml(e.to_string()))?;
            }
            XmlNode::CData(text) => {
                writer
                    .write_event(Event::CData(BytesCData::new(text.as_str())))
                    .map_err(|e| GpxError::Xml(e.to_string()))?;
            }
            XmlNode::Comment(text) => {
                writer
                    .write_event(Event::Comment(BytesText::from_escaped(text.as_str())))
                    .map_err(|e| GpxError::Xml(e.to_string()))?;
            }
        }
    }

    writer
        .write_event(Event::End(BytesEnd::new(elem.name.as_str())))
        .map_err(|e| GpxError::Xml(e.to_string()))?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_GPX: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<gpx version="1.1" creator="TestDevice" xmlns="http://www.topografix.com/GPX/1/1" xmlns:gpxtpx="http://www.garmin.com/xmlschemas/TrackPointExtension/v1">
  <metadata>
    <name>Alpine Loop &amp; Ridge</name>
    <desc>Morning hike</desc>
    <author><name>Jane Doe</name></author>
    <time>2026-05-01T07:00:00Z</time>
  </metadata>
  <wpt lat="46.5" lon="7.9">
    <ele>1200</ele>
    <name>Trailhead</name>
    <sym>Flag</sym>
  </wpt>
  <rte>
    <name>Backup Route</name>
    <rtept lat="46.50" lon="7.90"/>
    <rtept lat="46.52" lon="7.92"/>
  </rte>
  <trk>
    <name>Main Ridge Track</name>
    <type>hiking</type>
    <extensions>
      <custom>keep-me</custom>
    </extensions>
    <trkseg>
      <trkpt lat="46.500" lon="7.900">
        <ele>1200.0</ele>
        <time>2026-05-01T07:00:00Z</time>
        <extensions><gpxtpx:TrackPointExtension><gpxtpx:hr>118</gpxtpx:hr></gpxtpx:TrackPointExtension></extensions>
      </trkpt>
      <trkpt lat="46.505" lon="7.905">
        <ele>1300.0</ele>
        <time>2026-05-01T07:10:00Z</time>
      </trkpt>
      <trkpt lat="46.510" lon="7.910">
        <ele>1450.0</ele>
        <time>2026-05-01T07:25:00Z</time>
      </trkpt>
    </trkseg>
    <trkseg>
      <trkpt lat="46.515" lon="7.915">
        <ele>1400.0</ele>
        <time>2026-05-01T07:35:00Z</time>
      </trkpt>
      <trkpt lat="46.520" lon="7.920">
        <ele>1350.0</ele>
        <time>2026-05-01T07:45:00Z</time>
      </trkpt>
    </trkseg>
  </trk>
  <trk>
    <name>Second Unmodified Track</name>
    <trkseg>
      <trkpt lat="46.600" lon="8.000"/>
      <trkpt lat="46.601" lon="8.001"/>
    </trkseg>
  </trk>
  <extensions>
    <topLevelExt>preserve</topLevelExt>
  </extensions>
</gpx>"#;

    #[test]
    fn parse_and_summarize_preserves_metadata_and_stats() {
        let doc = GpxDocument::from_str(SAMPLE_GPX).expect("should parse sample GPX");
        let summary = doc.summarize();
        assert_eq!(summary.creator.as_deref(), Some("TestDevice"));
        assert_eq!(
            summary.metadata.as_ref().and_then(|m| m.name.as_deref()),
            Some("Alpine Loop & Ridge")
        );
        assert_eq!(summary.waypoints.len(), 1);
        assert_eq!(summary.routes.len(), 1);
        assert_eq!(summary.tracks.len(), 2);
        assert!(summary.other_data.has_top_extensions);

        let trk = &summary.tracks[0];
        assert_eq!(trk.name.as_deref(), Some("Main Ridge Track"));
        assert_eq!(trk.segments.len(), 2);
        assert_eq!(trk.nodes.len(), 5);
        assert_eq!(trk.stats.min_ele_m, Some(1200.0));
        assert_eq!(trk.stats.max_ele_m, Some(1450.0));
        assert_eq!(trk.stats.ele_gain_m, Some(250.0));
        assert_eq!(trk.stats.ele_loss_m, Some(100.0));
        assert_eq!(trk.stats.duration_secs, Some(45 * 60));
    }

    #[test]
    fn split_shared_node_duplicates_all_other_data_and_extensions() {
        let doc = GpxDocument::from_str(SAMPLE_GPX).expect("parse");
        let split = doc
            .split_track(0, 2, &SplitOptions::default())
            .expect("split at node 2");

        let xml1 = split.part1_doc.to_xml_string().expect("serialize 1");
        let xml2 = split.part2_doc.to_xml_string().expect("serialize 2");

        let reparsed1 = GpxDocument::from_str(&xml1).expect("reparse 1");
        let reparsed2 = GpxDocument::from_str(&xml2).expect("reparse 2");

        let s1 = reparsed1.summarize();
        let s2 = reparsed2.summarize();

        // Both keep metadata, waypoints, routes, second track, and top-level extensions
        assert_eq!(s1.metadata.as_ref().unwrap().name.as_deref(), Some("Alpine Loop & Ridge"));
        assert_eq!(s2.metadata.as_ref().unwrap().name.as_deref(), Some("Alpine Loop & Ridge"));
        assert_eq!(s1.waypoints.len(), 1);
        assert_eq!(s2.waypoints.len(), 1);
        assert_eq!(s1.routes.len(), 1);
        assert_eq!(s2.routes.len(), 1);
        assert_eq!(s1.tracks.len(), 2);
        assert_eq!(s2.tracks.len(), 2);
        assert_eq!(s1.tracks[1].nodes.len(), 2);
        assert_eq!(s2.tracks[1].nodes.len(), 2);
        assert!(s1.other_data.has_top_extensions);
        assert!(s2.other_data.has_top_extensions);

        // Track 0 split at node 2 (last point of segment 0):
        // Part 1 has nodes 0..=2 (1 segment, 3 points)
        // Part 2 has nodes 2..5 (2 segments: seg0 with [2], seg1 with [3,4])
        assert_eq!(s1.tracks[0].nodes.len(), 3);
        assert_eq!(s1.tracks[0].segments.len(), 1);
        assert_eq!(s2.tracks[0].nodes.len(), 3);
        assert_eq!(s2.tracks[0].segments.len(), 2);
        assert_eq!(s2.tracks[0].nodes[0].lat, 46.510);

        // Garmin TrackPointExtension preserved on node 0 in part 1, and track extension preserved on both
        assert!(xml1.contains("gpxtpx:hr>118</gpxtpx:hr"));
        assert!(xml1.contains("<custom>keep-me</custom>"));
        assert!(xml2.contains("<custom>keep-me</custom>"));
    }

    #[test]
    fn split_exclusive_at_segment_boundary_omits_empty_segment() {
        let doc = GpxDocument::from_str(SAMPLE_GPX).expect("parse");
        let opts = SplitOptions {
            include_split_node_in_both: false,
            part1_track_name: Some("Part One".to_string()),
            part2_track_name: Some("Part Two".to_string()),
        };
        let split = doc.split_track(0, 2, &opts).expect("split exclusive at 2");
        let s1 = split.part1_doc.summarize();
        let s2 = split.part2_doc.summarize();
        assert_eq!(s1.tracks[0].name.as_deref(), Some("Part One"));
        assert_eq!(s2.tracks[0].name.as_deref(), Some("Part Two"));
        assert_eq!(s1.tracks[0].nodes.len(), 3);
        assert_eq!(s2.tracks[0].nodes.len(), 2);
        assert_eq!(s2.tracks[0].segments.len(), 1);
    }

    #[test]
    fn split_rejects_endpoints() {
        let doc = GpxDocument::from_str(SAMPLE_GPX).expect("parse");
        assert!(doc.split_track(0, 0, &SplitOptions::default()).is_err());
        assert!(doc.split_track(0, 4, &SplitOptions::default()).is_err());
    }

    #[test]
    fn save_refuses_to_overwrite_original_file() {
        let dir = std::env::temp_dir().join("rust_gpx_test_no_overwrite");
        let _ = fs::create_dir_all(&dir);
        let orig = dir.join("orig.gpx");
        fs::write(&orig, SAMPLE_GPX).expect("write orig");

        let doc = GpxDocument::from_file(&orig).expect("read orig");
        let err = save_gpx_excluding_original(&doc, &orig, Some(&orig)).unwrap_err();
        assert!(matches!(err, GpxError::WouldOverwriteOriginal));

        let _ = fs::remove_file(&orig);
        let _ = fs::remove_dir(&dir);
    }

    #[test]
    fn sample_file_splits_and_saves_without_touching_original() {
        let sample_path = Path::new("examples/sample_alpine_loop.gpx");
        let original_bytes = fs::read(sample_path).expect("read sample");
        let doc = GpxDocument::from_file(sample_path).expect("parse sample");
        let summary = doc.summarize();
        assert_eq!(summary.tracks.len(), 1);
        assert_eq!(summary.tracks[0].nodes.len(), 20);
        assert_eq!(summary.waypoints.len(), 2);
        assert_eq!(summary.routes.len(), 1);

        let split = doc
            .split_track(0, 9, &SplitOptions::default())
            .expect("split at summit node 9");
        assert_eq!(split.part1_stats.point_count, 10);
        assert_eq!(split.part2_stats.point_count, 11);

        let dir = std::env::temp_dir().join("rust_gpx_test_split_save");
        let _ = fs::create_dir_all(&dir);
        let out1 = dir.join("part1.gpx");
        let out2 = dir.join("part2.gpx");

        save_gpx_excluding_original(&split.part1_doc, &out1, Some(sample_path))
            .expect("save part 1");
        save_gpx_excluding_original(&split.part2_doc, &out2, Some(sample_path))
            .expect("save part 2");

        let p1 = GpxDocument::from_file(&out1).expect("reparse part 1").summarize();
        let p2 = GpxDocument::from_file(&out2).expect("reparse part 2").summarize();
        assert_eq!(p1.waypoints.len(), 2);
        assert_eq!(p2.waypoints.len(), 2);
        assert_eq!(p1.routes.len(), 1);
        assert_eq!(p2.routes.len(), 1);
        assert_eq!(
            p1.metadata.as_ref().and_then(|m| m.name.as_deref()),
            Some("Lauterbrunnen Ridge & Meadow Loop")
        );
        assert_eq!(
            p2.metadata.as_ref().and_then(|m| m.name.as_deref()),
            Some("Lauterbrunnen Ridge & Meadow Loop")
        );
        assert_eq!(p1.tracks[0].nodes.len(), 10);
        assert_eq!(p2.tracks[0].nodes.len(), 11);

        // Original file untouched
        assert_eq!(fs::read(sample_path).unwrap(), original_bytes);

        let _ = fs::remove_file(&out1);
        let _ = fs::remove_file(&out2);
        let _ = fs::remove_dir(&dir);
    }
}

