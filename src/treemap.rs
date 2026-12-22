// ============================================================================
// Module:       treemap
// Description:  Lays a repository out as nested rectangles: areas, the
//               folders in them, and a tile per file.
//
// Dependencies: egui (Rect only); crate::repo
// ============================================================================

//! The map's geometry.
//!
//! A squarified treemap (Bruls, Huizing and van Wijk, 2000): each folder's
//! children are packed in rows, keeping tiles as near square as they go.
//! The layout is a pure function of the files and the space, so a file
//! stays where it is while agents move about, and somebody using it daily
//! learns the map as they would a street plan.
//!
//! ## What a tile's size means
//!
//! Size on disk, damped, with source code counted in full and everything
//! else at a fraction ([`weight`]). Undamped, a lockfile and a changelog
//! would be the biggest things in the repository; the map is for finding
//! code.

use std::collections::HashMap;

use egui::{Rect, Vec2, pos2, vec2};

use crate::repo::Repo;

/// The height of an area's title strip.
pub const TITLE_HEIGHT: f32 = 22.0;

/// The gap between areas.
const AREA_GAP: f32 = 6.0;

/// The gap between tiles.
const TILE_GAP: f32 = 2.0;

/// The padding inside an area, around its tiles.
const AREA_PADDING: f32 = 4.0;

/// One place in the tree: a folder with children, or a file.
#[derive(Clone, Debug, Default)]
struct Node {
    /// Children, heaviest first.
    children: Vec<usize>,
    /// The file, for a leaf.
    file: Option<usize>,
    /// The whole subtree's weight.
    weight: f32,
}

/// A repository's files as a weighted tree, ready to lay out at any size.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    nodes: Vec<Node>,
    /// Each area's node, in [`Repo::areas`] order.
    areas: Vec<usize>,
}

/// An area's place on the map.
#[derive(Clone, Copy, Debug)]
pub struct AreaTile {
    /// Index into [`Repo::areas`].
    pub area: usize,
    /// The whole area.
    pub rect: Rect,
    /// Its title strip; empty when the area is too small to have one.
    pub title: Rect,
}

/// A file's place on the map.
#[derive(Clone, Copy, Debug)]
pub struct FileTile {
    /// Index into [`Repo::files`].
    pub file: usize,
    /// Its tile.
    pub rect: Rect,
}

/// Where everything is.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    /// The areas.
    pub areas: Vec<AreaTile>,
    /// The files, grouped by area.
    pub files: Vec<FileTile>,
}

/// Whether a path is source code.
fn is_code(path: &str) -> bool {
    /// Extensions counted in full.
    const CODE: [&str; 22] = [
        "rs", "glsl", "wgsl", "vert", "frag", "js", "mjs", "ts", "tsx", "jsx", "svelte", "vue",
        "py", "go", "c", "h", "cpp", "hpp", "java", "cs", "swift", "kt",
    ];
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| CODE.contains(&extension))
}

/// How much room a file gets.
#[must_use]
pub fn weight(path: &str, size: u64) -> f32 {
    /// The share of a source file's room anything else gets.
    const OTHER: f32 = 0.22;
    /// Below this a file still gets a tile that can be seen.
    const LEAST: f32 = 400.0;
    /// Under 1, so a file ten times the size gets about five times the room.
    const DAMPING: f32 = 0.72;
    /// Pictures and data are large for reasons that are not work.
    const OTHER_MOST: f32 = 20_000.0;
    let size = size as f32;
    if is_code(path) {
        size.max(LEAST).powf(DAMPING)
    } else {
        size.clamp(LEAST, OTHER_MOST).powf(DAMPING) * OTHER
    }
}

impl Tree {
    /// Builds the tree for `repo`.
    #[must_use]
    pub fn new(repo: &Repo) -> Self {
        let mut nodes: Vec<Node> = repo.areas.iter().map(|_| Node::default()).collect();
        let areas: Vec<usize> = (0..nodes.len()).collect();
        let mut folders: HashMap<(usize, &str), usize> = HashMap::new();
        for (index, file) in repo.files.iter().enumerate() {
            let weight = weight(&file.path, file.size);
            // The folders between the area and the file, outermost first.
            let start = repo
                .areas
                .get(file.area)
                .filter(|area| crate::repo::is_within(&file.path, area))
                .map_or(0, |area| area.len() + 1);
            let mut parent = file.area;
            let mut search = start;
            let mut above = vec![parent];
            while let Some(slash) = file.path.get(search..).and_then(|rest| rest.find('/')) {
                let end = search + slash;
                let folder = file.path.get(..end).unwrap_or_default();
                parent = *folders.entry((file.area, folder)).or_insert_with(|| {
                    nodes.push(Node::default());
                    let made = nodes.len() - 1;
                    if let Some(node) = nodes.get_mut(parent) {
                        node.children.push(made);
                    }
                    made
                });
                above.push(parent);
                search = end + 1;
            }
            nodes.push(Node {
                file: Some(index),
                weight,
                ..Node::default()
            });
            let leaf = nodes.len() - 1;
            if let Some(node) = nodes.get_mut(parent) {
                node.children.push(leaf);
            }
            for folder in above {
                if let Some(node) = nodes.get_mut(folder) {
                    node.weight += weight;
                }
            }
        }
        let weights: Vec<f32> = nodes.iter().map(|node| node.weight).collect();
        for node in &mut nodes {
            node.children
                .sort_by(|a, b| by_weight(weights.get(*b), weights.get(*a)));
        }
        Self { nodes, areas }
    }

    /// Lays the tree out in `space`: every area, or `only` one filling it.
    #[must_use]
    pub fn layout(&self, space: Rect, only: Option<usize>) -> Layout {
        let mut out = Layout::default();
        let mut areas: Vec<usize> = match only {
            Some(area) => vec![area],
            None => (0..self.areas.len()).collect(),
        };
        areas.sort_by(|a, b| by_weight(self.area_weight(*b), self.area_weight(*a)));
        let weights: Vec<f32> = areas
            .iter()
            .map(|area| self.area_weight(*area).copied().unwrap_or_default())
            .collect();
        for (area, rect) in areas.iter().zip(squarify(&weights, space)) {
            let rect = rect.shrink(if only.is_some() { 0.0 } else { AREA_GAP / 2.0 });
            let titled = rect.height() > TITLE_HEIGHT * 2.0 && rect.width() > 44.0;
            let strip = if titled { TITLE_HEIGHT } else { 0.0 };
            let title = Rect::from_min_size(rect.min, vec2(rect.width(), strip));
            out.areas.push(AreaTile {
                area: *area,
                rect,
                title,
            });
            let pad = AREA_PADDING
                .min(rect.width() / 6.0)
                .min(rect.height() / 6.0);
            let top = if titled { strip } else { pad };
            let inside = Rect::from_min_max(
                pos2(rect.left() + pad, rect.top() + top),
                pos2(rect.right() - pad, rect.bottom() - pad),
            );
            if let Some(root) = self.areas.get(*area) {
                self.place(*root, inside, &mut out.files);
            }
        }
        out
    }

    /// The weight of an area, if there is such an area.
    fn area_weight(&self, area: usize) -> Option<&f32> {
        let node = self.areas.get(area)?;
        self.nodes.get(*node).map(|node| &node.weight)
    }

    /// Places every file under `root` in `space`.
    fn place(&self, root: usize, space: Rect, files: &mut Vec<FileTile>) {
        let mut pending = vec![(root, space)];
        while let Some((index, rect)) = pending.pop() {
            let Some(node) = self.nodes.get(index) else {
                continue;
            };
            if let Some(file) = node.file {
                // A tile too small for its gap keeps half its width instead.
                let gap = vec2(
                    (TILE_GAP / 2.0).min(rect.width() / 4.0),
                    (TILE_GAP / 2.0).min(rect.height() / 4.0),
                );
                files.push(FileTile {
                    file,
                    rect: rect.shrink2(gap),
                });
                continue;
            }
            let weights: Vec<f32> = node
                .children
                .iter()
                .map(|child| self.nodes.get(*child).map_or(0.0, |child| child.weight))
                .collect();
            pending.extend(node.children.iter().copied().zip(squarify(&weights, rect)));
        }
    }
}

/// Orders two weights; missing ones are equal.
fn by_weight(a: Option<&f32>, b: Option<&f32>) -> std::cmp::Ordering {
    match (a, b) {
        (Some(a), Some(b)) => a.total_cmp(b),
        _ => std::cmp::Ordering::Equal,
    }
}

/// Divides `space` into one rectangle per weight, in order. `weights` run
/// heaviest first.
fn squarify(weights: &[f32], space: Rect) -> Vec<Rect> {
    let total: f32 = weights.iter().sum();
    let mut placed = Vec::with_capacity(weights.len());
    if total <= 0.0 || space.width() <= 0.0 || space.height() <= 0.0 {
        placed.resize(weights.len(), Rect::from_min_size(space.min, Vec2::ZERO));
        return placed;
    }
    let scale = space.area() / total;
    let mut left = space;
    let mut rest = weights;
    while !rest.is_empty() {
        let side = left.width().min(left.height()).max(f32::EPSILON);
        // Grow the row while its worst tile gets squarer.
        let mut count = 0;
        let mut area = 0.0;
        let mut worst = f32::INFINITY;
        let largest = rest.first().copied().unwrap_or_default() * scale;
        for weight in rest {
            let tile = weight * scale;
            let sum = area + tile;
            let thick = sum / side;
            let ratio = |tile: f32| {
                let long = tile / thick;
                (long / thick).max(thick / long.max(f32::EPSILON))
            };
            let next = ratio(largest).max(ratio(tile));
            if count > 0 && next > worst {
                break;
            }
            worst = next;
            area = sum;
            count += 1;
        }
        let (row, after) = rest.split_at(count);
        let thick = (area / side).min(left.width().max(left.height()));
        let mut along = 0.0;
        for weight in row {
            let long = if area > 0.0 {
                weight * scale / area * side
            } else {
                0.0
            };
            placed.push(if left.width() >= left.height() {
                Rect::from_min_size(left.min + vec2(0.0, along), vec2(thick, long))
            } else {
                Rect::from_min_size(left.min + vec2(along, 0.0), vec2(long, thick))
            });
            along += long;
        }
        if left.width() >= left.height() {
            left.min.x += thick;
        } else {
            left.min.y += thick;
        }
        rest = after;
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::{Tree, squarify, weight};
    use crate::repo::tests::demo;
    use egui::{Rect, pos2, vec2};

    const SPACE: Rect = Rect::from_min_max(pos2(10.0, 20.0), pos2(610.0, 420.0));

    #[test]
    fn rectangles_fill_the_space_in_proportion() {
        let weights = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let rects = squarify(&weights, SPACE);
        let total: f32 = weights.iter().sum();
        for (rect, weight) in rects.iter().zip(weights) {
            let share = rect.area() / SPACE.area();
            assert!((share - weight / total).abs() < 0.001, "{weight}: {share}");
            assert!(SPACE.expand(0.1).contains_rect(*rect), "{rect:?} is inside");
        }
    }

    #[test]
    fn rectangles_do_not_overlap() {
        let rects = squarify(&[5.0, 4.0, 3.0, 2.0, 1.0, 1.0], SPACE);
        for (index, a) in rects.iter().enumerate() {
            for b in rects.iter().skip(index + 1) {
                let shared = a.intersect(*b);
                let overlaps = shared.width() > 0.1 && shared.height() > 0.1;
                assert!(!overlaps, "{a:?} and {b:?}");
            }
        }
    }

    #[test]
    fn every_file_has_one_tile_inside_its_area() {
        let repo = demo();
        let layout = Tree::new(&repo).layout(SPACE, None);
        assert_eq!(layout.files.len(), repo.files.len(), "one each");
        for tile in &layout.files {
            let area = repo.files.get(tile.file).map(|file| file.area);
            let home = layout.areas.iter().find(|a| Some(a.area) == area);
            assert!(
                home.is_some_and(|home| home.rect.expand(0.1).contains_rect(tile.rect)),
                "file {} is in its area",
                tile.file
            );
        }
    }

    #[test]
    fn one_area_can_fill_the_map() {
        let repo = demo();
        let layout = Tree::new(&repo).layout(SPACE, Some(1));
        assert_eq!(layout.areas.len(), 1, "only that area");
        assert_eq!(
            layout.areas.first().map(|a| a.rect),
            Some(SPACE),
            "all the room"
        );
    }

    #[test]
    fn nothing_and_no_room_are_survived() {
        assert!(squarify(&[], SPACE).is_empty(), "no weights");
        let flat = Rect::from_min_size(pos2(0.0, 0.0), vec2(0.0, 10.0));
        assert_eq!(squarify(&[1.0, 2.0], flat).len(), 2, "still one each");
    }

    #[test]
    fn code_outweighs_a_lockfile() {
        assert!(
            weight("src/app.rs", 60_000) > weight("Cargo.lock", 200_000),
            "the map is for finding code"
        );
    }
}
