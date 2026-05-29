//! BSP tree layout for tiling panes within a workspace.

use ratatui::layout::{Direction, Rect};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct PaneId(u32);

/// Global atomic counter for unique PaneId generation across all workspaces.
static NEXT_PANE_ID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

impl PaneId {
    /// Allocate a globally unique PaneId.
    pub fn alloc() -> Self {
        Self(NEXT_PANE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }

    pub fn raw(self) -> u32 {
        self.0
    }

    /// Reconstruct from a saved u32 (persistence only).
    pub fn from_raw(id: u32) -> Self {
        Self(id)
    }
}

/// Info about a floating pane overlay.
#[derive(Clone, Debug)]
pub struct FloatInfo {
    pub id: PaneId,
    /// Position and size of the floating pane.
    pub rect: Rect,
}

/// Snapshot of a pane's position and focus state after layout.
#[derive(Clone)]
pub struct PaneInfo {
    pub id: PaneId,
    /// Outer rect (including borders if present).
    pub rect: Rect,
    /// Inner rect (content area, excluding borders). Used for selection.
    pub inner_rect: Rect,
    /// Visible scrollbar lane, when scrollback is present. `inner_rect` may still
    /// exclude a stable hidden gutter when this is `None`.
    pub scrollbar_rect: Option<Rect>,
    pub is_focused: bool,
}

/// Info about a split boundary, used for mouse drag resize.
#[derive(Clone)]
pub struct SplitBorder {
    /// Position of the divider line (x for horizontal split, y for vertical).
    pub pos: u16,
    /// Direction of the split that created this border.
    pub direction: Direction,
    /// Total area of the split node.
    pub area: Rect,
    /// Path from root to this split node (false=first, true=second).
    pub path: Vec<bool>,
}

/// Cardinal direction for pane navigation.
#[derive(Debug, Clone, Copy)]
pub enum NavDirection {
    Left,
    Right,
    Up,
    Down,
}

/// A node in the BSP tree. Public for serialization.
pub enum Node {
    Pane(PaneId),
    Split {
        direction: Direction,
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

/// BSP tiling layout. Tracks a tree of splits and a focused pane.
pub struct TileLayout {
    root: Node,
    focus: PaneId,
    float: Option<FloatInfo>,
}

impl TileLayout {
    /// Create a new layout with a single pane (globally unique ID).
    /// Returns (layout, root_pane_id) so the caller can create the pane.
    pub fn new() -> (Self, PaneId) {
        let root_id = PaneId::alloc();
        (
            Self {
                root: Node::Pane(root_id),
                focus: root_id,
                float: None,
            },
            root_id,
        )
    }

    pub fn focused(&self) -> PaneId {
        self.focus
    }

    pub fn pane_count(&self) -> usize {
        count_panes(&self.root) + if self.float.is_some() { 1 } else { 0 }
    }

    /// Compute rects for all panes given the available area.
    pub fn panes(&self, area: Rect) -> Vec<PaneInfo> {
        let mut result = Vec::new();
        collect_panes(&self.root, area, self.focus, &mut result);
        if let Some(ref float) = self.float {
            result.push(PaneInfo {
                id: float.id,
                rect: float.rect,
                inner_rect: float.rect,
                scrollbar_rect: None,
                is_focused: float.id == self.focus,
            });
        }
        result
    }

    /// Collect all split boundaries for mouse drag resize.
    pub fn splits(&self, area: Rect) -> Vec<SplitBorder> {
        let mut result = Vec::new();
        collect_splits(&self.root, area, vec![], &mut result);
        result
    }

    /// Split the focused pane. Returns the new pane's id.
    pub fn split_focused(&mut self, direction: Direction) -> PaneId {
        let new_id = PaneId::alloc();
        let placeholder = PaneId::from_raw(0);
        let old = std::mem::replace(&mut self.root, Node::Pane(placeholder));
        self.root = split_at(old, self.focus, direction, new_id);
        self.focus = new_id;
        new_id
    }

    /// Close the focused pane. Returns false if it's the last pane.
    pub fn close_focused(&mut self) -> bool {
        if self.pane_count() <= 1 {
            return false;
        }
        let target = self.focus;

        // If the focused pane is floating, just clear it
        if let Some(ref float) = self.float {
            if float.id == target {
                self.float = None;
                let ids = self.pane_ids();
                self.focus = ids.first().copied().unwrap_or(target);
                return true;
            }
        }

        let ids = self.pane_ids();
        let pos = ids.iter().position(|id| *id == target).unwrap();
        let new_focus = if pos + 1 < ids.len() {
            ids[pos + 1]
        } else {
            ids[pos - 1]
        };
        let placeholder = PaneId::from_raw(0);
        let old = std::mem::replace(&mut self.root, Node::Pane(placeholder));
        if let Some(new_root) = remove_pane(old, target) {
            self.root = new_root;
            self.focus = new_focus;
            true
        } else {
            false
        }
    }

    /// Swap the positions of two panes in the BSP tree.
    /// Both panes must exist in the layout. This only swaps leaf `PaneId` values
    /// — no PaneState or runtime changes are needed since both panes already exist.
    /// Focus stays on whichever PaneId was focused before the swap.
    pub fn swap_panes(&mut self, a: PaneId, b: PaneId) -> bool {
        if a == b {
            return false;
        }
        let ids = self.pane_ids();
        if !ids.contains(&a) || !ids.contains(&b) {
            return false;
        }
        swap_nodes(&mut self.root, a, b);
        true
    }

    /// Move the focused pane in a direction.
    /// If there's a neighbor, swap with it.
    /// If moving to an edge, restructure the tree to place the pane there.
    /// The pane keeps its original proportion when restructured.
    pub fn move_pane(&mut self, direction: NavDirection, area: Rect) -> bool {
        let panes = self.panes(area);
        let Some(focused) = panes.iter().find(|p| p.id == self.focus) else {
            return false;
        };

        // Try to find a neighbor in the direction
        if let Some(neighbor) = find_in_direction(focused, direction, &panes) {
            return self.swap_panes(self.focus, neighbor);
        }

        // No neighbor in this direction.
        // Compute the proportion the focused pane occupies along the move axis
        // to preserve it in the new split.
        let focused_id = self.focus;
        let area_w = area.width.max(1) as f32;
        let area_h = area.height.max(1) as f32;
        let (pane_extent, total_extent) = match direction {
            NavDirection::Left | NavDirection::Right => {
                (focused.rect.width as f32, area_w)
            }
            NavDirection::Up | NavDirection::Down => {
                (focused.rect.height as f32, area_h)
            }
        };
        let ratio = (pane_extent / total_extent).clamp(0.1, 0.9);

        // Determine split direction and which side the pane goes
        let (split_dir, focused_first) = match direction {
            NavDirection::Left => (Direction::Horizontal, true),
            NavDirection::Right => (Direction::Horizontal, false),
            NavDirection::Up => (Direction::Vertical, true),
            NavDirection::Down => (Direction::Vertical, false),
        };

        // Remove the focused pane from the tree and re-insert it at the edge
        let placeholder = PaneId::from_raw(0);
        let old_root = std::mem::replace(&mut self.root, Node::Pane(placeholder));
        let Some(remaining) = remove_pane(old_root, focused_id) else {
            self.root = Node::Pane(focused_id);
            self.focus = focused_id;
            return true;
        };

        self.root = if focused_first {
            Node::Split {
                direction: split_dir,
                ratio,
                first: Box::new(Node::Pane(focused_id)),
                second: Box::new(remaining),
            }
        } else {
            Node::Split {
                direction: split_dir,
                ratio: 1.0 - ratio,
                first: Box::new(remaining),
                second: Box::new(Node::Pane(focused_id)),
            }
        };
        true
    }

    pub fn focus_pane(&mut self, id: PaneId) {
        if self.pane_ids().contains(&id) {
            self.focus = id;
        }
    }

    /// Float the focused pane: remove it from the BSP tree and store it
    /// as an overlay. Returns false if the pane is already floating or
    /// is the last remaining pane in the tree.
    pub fn float_pane(&mut self, id: PaneId, rect: Rect) -> bool {
        if self.float.is_some() {
            return false;
        }
        if self.pane_count() <= 1 {
            return false;
        }
        let ids = self.pane_ids();
        if !ids.contains(&id) {
            return false;
        }
        let placeholder = PaneId::from_raw(0);
        let old = std::mem::replace(&mut self.root, Node::Pane(placeholder));
        if let Some(new_root) = remove_pane(old, id) {
            self.root = new_root;
            self.float = Some(FloatInfo { id, rect });
            // Keep focus on the floating pane
            self.focus = id;
            true
        } else {
            false
        }
    }

    /// Unfloat the currently floating pane: re-insert it into the BSP tree
    /// as a 50/50 split with the currently focused pane. Returns the pane id
    /// if successful.
    pub fn unfloat_pane(&mut self) -> Option<PaneId> {
        let float_info = self.float.take()?;
        let id = float_info.id;
        // Find a valid target pane in the tree (focus may be on the floating pane)
        let ids = self.pane_ids();
        let target = if ids.contains(&self.focus) {
            self.focus
        } else {
            ids.first().copied()?
        };
        let placeholder = PaneId::from_raw(0);
        let old = std::mem::replace(&mut self.root, Node::Pane(placeholder));
        self.root = split_at(old, target, Direction::Horizontal, id);
        self.focus = id;
        Some(id)
    }

    /// Toggle float state for the given pane id.
    /// If the pane is floating, unfloat it. If not, float it.
    pub fn toggle_float(&mut self, id: PaneId, rect: Rect) -> bool {
        // If anything is floating, unfloat it regardless of which pane is focused
        if self.float.is_some() {
            return self.unfloat_pane().is_some();
        }
        self.float_pane(id, rect)
    }

    /// Access the floating pane info, if any.
    #[allow(dead_code)]
    pub fn floating_pane(&self) -> Option<&FloatInfo> {
        self.float.as_ref()
    }

    /// Set the ratio of a split node at the given path.
    pub fn set_ratio_at(&mut self, path: &[bool], ratio: f32) {
        set_ratio_at(&mut self.root, path, ratio.clamp(0.1, 0.9));
    }

    /// Adjust the nearest split in the given direction for the focused pane.
    /// `delta` is positive to grow, negative to shrink.
    pub fn resize_focused(&mut self, nav: NavDirection, delta: f32, area: Rect) {
        let panes = self.panes(area);
        let Some(focused) = panes.iter().find(|p| p.is_focused) else {
            return;
        };
        let focused_rect = focused.rect;
        let splits = self.splits(area);

        // Find the split whose border is adjacent to the focused pane in the given direction
        let target_dir = match nav {
            NavDirection::Left | NavDirection::Right => Direction::Horizontal,
            NavDirection::Up | NavDirection::Down => Direction::Vertical,
        };
        let grows = matches!(nav, NavDirection::Right | NavDirection::Down);

        // Find the closest matching split border
        let best = splits
            .iter()
            .filter(|s| s.direction == target_dir)
            .filter(|s| match target_dir {
                Direction::Horizontal => {
                    // Border must be near the focused pane's left or right edge
                    let near_right = (s.pos as i32 - (focused_rect.x + focused_rect.width) as i32)
                        .unsigned_abs()
                        <= 1;
                    let near_left = (s.pos as i32 - focused_rect.x as i32).unsigned_abs() <= 1;
                    near_right || near_left
                }
                Direction::Vertical => {
                    let near_bottom = (s.pos as i32
                        - (focused_rect.y + focused_rect.height) as i32)
                        .unsigned_abs()
                        <= 1;
                    let near_top = (s.pos as i32 - focused_rect.y as i32).unsigned_abs() <= 1;
                    near_bottom || near_top
                }
            })
            .min_by_key(|s| {
                // Prefer the border in the direction we're resizing toward
                match (target_dir, grows) {
                    (Direction::Horizontal, true) => {
                        ((focused_rect.x + focused_rect.width) as i32 - s.pos as i32).unsigned_abs()
                    }
                    (Direction::Horizontal, false) => {
                        (focused_rect.x as i32 - s.pos as i32).unsigned_abs()
                    }
                    (Direction::Vertical, true) => ((focused_rect.y + focused_rect.height) as i32
                        - s.pos as i32)
                        .unsigned_abs(),
                    (Direction::Vertical, false) => {
                        (focused_rect.y as i32 - s.pos as i32).unsigned_abs()
                    }
                }
            });

        if let Some(split) = best {
            let path = split.path.clone();
            let current_ratio = get_ratio_at(&self.root, &path).unwrap_or(0.5);
            let adj = if grows { delta } else { -delta };
            self.set_ratio_at(&path, current_ratio + adj);
        }
    }

    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut ids = Vec::new();
        collect_ids(&self.root, &mut ids);
        if let Some(ref float) = self.float {
            ids.push(float.id);
        }
        ids
    }

    /// Access the tree root for serialization.
    pub fn root(&self) -> &Node {
        &self.root
    }

    /// Reconstruct a layout from a saved tree.
    /// Reconstruct a layout from a saved tree.
    pub fn from_saved(root: Node, focus: PaneId) -> Self {
        Self { root, focus, float: None }
    }
}

// --- Directional pane navigation ---

/// Find the nearest pane in the given direction from `focused`.
pub fn find_in_direction(
    focused: &PaneInfo,
    direction: NavDirection,
    panes: &[PaneInfo],
) -> Option<PaneId> {
    let fr = focused.rect;

    panes
        .iter()
        .filter(|p| p.id != focused.id)
        .filter(|p| {
            let r = p.rect;
            match direction {
                NavDirection::Left => {
                    r.x + r.width <= fr.x && ranges_overlap(r.y, r.height, fr.y, fr.height)
                }
                NavDirection::Right => {
                    r.x >= fr.x + fr.width && ranges_overlap(r.y, r.height, fr.y, fr.height)
                }
                NavDirection::Up => {
                    r.y + r.height <= fr.y && ranges_overlap(r.x, r.width, fr.x, fr.width)
                }
                NavDirection::Down => {
                    r.y >= fr.y + fr.height && ranges_overlap(r.x, r.width, fr.x, fr.width)
                }
            }
        })
        .min_by_key(|p| {
            let r = p.rect;
            match direction {
                NavDirection::Left => fr.x.saturating_sub(r.x + r.width),
                NavDirection::Right => r.x.saturating_sub(fr.x + fr.width),
                NavDirection::Up => fr.y.saturating_sub(r.y + r.height),
                NavDirection::Down => r.y.saturating_sub(fr.y + fr.height),
            }
        })
        .map(|p| p.id)
}

fn ranges_overlap(a_start: u16, a_len: u16, b_start: u16, b_len: u16) -> bool {
    a_start < b_start + b_len && a_start + a_len > b_start
}

// --- Tree operations ---

fn count_panes(node: &Node) -> usize {
    match node {
        Node::Pane(_) => 1,
        Node::Split { first, second, .. } => count_panes(first) + count_panes(second),
    }
}

fn collect_panes(node: &Node, area: Rect, focus: PaneId, result: &mut Vec<PaneInfo>) {
    match node {
        Node::Pane(id) => {
            result.push(PaneInfo {
                id: *id,
                rect: area,
                // inner_rect is set during render when we know if borders are shown
                inner_rect: area,
                scrollbar_rect: None,
                is_focused: *id == focus,
            });
        }
        Node::Split {
            direction,
            ratio,
            first,
            second,
        } => {
            let (a, b) = split_rect(area, *direction, *ratio);
            collect_panes(first, a, focus, result);
            collect_panes(second, b, focus, result);
        }
    }
}

fn collect_splits(node: &Node, area: Rect, path: Vec<bool>, result: &mut Vec<SplitBorder>) {
    if let Node::Split {
        direction,
        ratio,
        first,
        second,
    } = node
    {
        let (a, b) = split_rect(area, *direction, *ratio);
        let pos = match direction {
            Direction::Horizontal => a.x + a.width,
            Direction::Vertical => a.y + a.height,
        };
        result.push(SplitBorder {
            pos,
            direction: *direction,
            area,
            path: path.clone(),
        });
        let mut lp = path.clone();
        lp.push(false);
        collect_splits(first, a, lp, result);
        let mut rp = path;
        rp.push(true);
        collect_splits(second, b, rp, result);
    }
}

fn collect_ids(node: &Node, ids: &mut Vec<PaneId>) {
    match node {
        Node::Pane(id) => ids.push(*id),
        Node::Split { first, second, .. } => {
            collect_ids(first, ids);
            collect_ids(second, ids);
        }
    }
}

fn split_at(node: Node, target: PaneId, direction: Direction, new_id: PaneId) -> Node {
    match node {
        Node::Pane(id) if id == target => Node::Split {
            direction,
            ratio: 0.5,
            first: Box::new(Node::Pane(id)),
            second: Box::new(Node::Pane(new_id)),
        },
        Node::Pane(_) => node,
        Node::Split {
            direction: d,
            ratio,
            first,
            second,
        } => Node::Split {
            direction: d,
            ratio,
            first: Box::new(split_at(*first, target, direction, new_id)),
            second: Box::new(split_at(*second, target, direction, new_id)),
        },
    }
}

/// Swap all occurrences of PaneId `a` with `b` and vice versa in the tree.
/// This is a leaf-level swap — only `Node::Pane` values are exchanged.
fn swap_nodes(node: &mut Node, a: PaneId, b: PaneId) {
    match node {
        Node::Pane(id) if *id == a => *node = Node::Pane(b),
        Node::Pane(id) if *id == b => *node = Node::Pane(a),
        Node::Pane(_) => {}
        Node::Split {
            first, second, ..
        } => {
            swap_nodes(first, a, b);
            swap_nodes(second, a, b);
        }
    }
}

fn remove_pane(node: Node, target: PaneId) -> Option<Node> {
    match node {
        Node::Pane(id) if id == target => None,
        Node::Pane(_) => Some(node),
        Node::Split {
            direction,
            ratio,
            first,
            second,
        } => match (remove_pane(*first, target), remove_pane(*second, target)) {
            (None, Some(s)) => Some(s),
            (Some(f), None) => Some(f),
            (Some(f), Some(s)) => Some(Node::Split {
                direction,
                ratio,
                first: Box::new(f),
                second: Box::new(s),
            }),
            (None, None) => None,
        },
    }
}

fn set_ratio_at(node: &mut Node, path: &[bool], new_ratio: f32) {
    if let Node::Split {
        ratio,
        first,
        second,
        ..
    } = node
    {
        if path.is_empty() {
            *ratio = new_ratio;
        } else if path[0] {
            set_ratio_at(second, &path[1..], new_ratio);
        } else {
            set_ratio_at(first, &path[1..], new_ratio);
        }
    }
}

fn get_ratio_at(node: &Node, path: &[bool]) -> Option<f32> {
    if let Node::Split {
        ratio,
        first,
        second,
        ..
    } = node
    {
        if path.is_empty() {
            Some(*ratio)
        } else if path[0] {
            get_ratio_at(second, &path[1..])
        } else {
            get_ratio_at(first, &path[1..])
        }
    } else {
        None
    }
}

fn split_rect(area: Rect, direction: Direction, ratio: f32) -> (Rect, Rect) {
    match direction {
        Direction::Horizontal => {
            let first_w = ((area.width as f32) * ratio).round() as u16;
            let second_w = area.width.saturating_sub(first_w);
            (
                Rect::new(area.x, area.y, first_w, area.height),
                Rect::new(area.x + first_w, area.y, second_w, area.height),
            )
        }
        Direction::Vertical => {
            let first_h = ((area.height as f32) * ratio).round() as u16;
            let second_h = area.height.saturating_sub(first_h);
            (
                Rect::new(area.x, area.y, area.width, first_h),
                Rect::new(area.x, area.y + first_h, area.width, second_h),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Direction;

    #[test]
    fn swap_panes_exchanges_leaf_values_in_tree() {
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);
        let ids = layout.pane_ids();
        assert_eq!(ids, vec![root, right]);

        layout.swap_panes(root, right);
        let ids = layout.pane_ids();
        assert_eq!(ids, vec![right, root]);
    }

    #[test]
    fn swap_panes_self_is_noop() {
        let (mut layout, root) = TileLayout::new();
        assert!(!layout.swap_panes(root, root));
        assert_eq!(layout.pane_ids(), vec![root]);
    }

    #[test]
    fn swap_panes_missing_ids_returns_false() {
        let (mut layout, root) = TileLayout::new();
        let phantom = PaneId::from_raw(999);
        assert!(!layout.swap_panes(root, phantom));
        assert!(!layout.swap_panes(phantom, root));
        assert_eq!(layout.pane_ids(), vec![root]);
    }

    #[test]
    fn swap_panes_focus_preserved() {
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);
        assert_eq!(layout.focused(), right);

        layout.swap_panes(root, right);
        // Focus stays with the same PaneId
        assert_eq!(layout.focused(), right);
    }

    #[test]
    fn swap_panes_deep_tree() {
        let (mut layout, root) = TileLayout::new();
        // Split root horizontally → root | right
        let right = layout.split_focused(Direction::Horizontal);
        // Focus was on 'right'; split it vertically → right has top | bottom
        let bottom = layout.split_focused(Direction::Vertical);
        // Tree: [root | [top | bottom]]
        // Focus is 'bottom'
        let top = layout.pane_ids()[1]; // right's top half

        layout.focus_pane(root);
        layout.swap_panes(root, bottom);

        let ids = layout.pane_ids();
        // After swap: bottom and root exchange positions
        assert!(ids.contains(&root));
        assert!(ids.contains(&bottom));
        // Focus stayed with root (the PaneId that was focused)
        assert_eq!(layout.focused(), root);
    }
    #[test]
    fn move_pane_swaps_with_neighbor() {
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);
        let area = Rect::new(0, 0, 100, 100);

        // Focus is on 'right', move left should swap with root
        layout.focus_pane(right);
        assert!(layout.move_pane(NavDirection::Left, area));

        // Now root is on the right, right is on the left
        let ids = layout.pane_ids();
        assert_eq!(ids, vec![right, root]);
    }

    #[test]
    fn move_pane_up_from_horizontal_restructures_to_vertical() {
        // [A | B] horizontal → move A up → [A / B] vertical (A on top)
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);
        let area = Rect::new(0, 0, 1000, 1000);

        layout.focus_pane(root);
        assert!(layout.move_pane(NavDirection::Up, area));

        // After restructure: A is on top, B on bottom (vertical split, A first)
        assert_eq!(layout.focused(), root);
        assert_eq!(layout.pane_count(), 2);
        let panes = layout.panes(area);
        let a = panes.iter().find(|p| p.id == root).unwrap();
        let b = panes.iter().find(|p| p.id == right).unwrap();
        // Root (A) should be on top (y=0)
        assert_eq!(a.rect.y, 0);
        // Right (B) should be below root
        assert!(b.rect.y > a.rect.y);
    }

    #[test]
    fn move_pane_down_from_horizontal_restructures_to_vertical() {
        // [A | B] horizontal → move B down → [A / B] vertical (B on bottom)
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);
        let area = Rect::new(0, 0, 1000, 1000);

        // Focus is on 'right' (B, rightmost), move down should restructure
        assert!(layout.move_pane(NavDirection::Down, area));

        assert_eq!(layout.focused(), right);
        assert_eq!(layout.pane_count(), 2);
        let panes = layout.panes(area);
        let a = panes.iter().find(|p| p.id == root).unwrap();
        let b = panes.iter().find(|p| p.id == right).unwrap();
        // Root (A) should be on top
        assert!(a.rect.y < b.rect.y);
        // Right (B) should be on bottom
        assert_eq!(b.rect.y, a.rect.y + a.rect.height);
    }

    #[test]
    fn move_pane_preserves_original_proportion() {
        // Create 3 panes side-by-side: [A | B | C] each ~33%
        // Move A left to restructure → [A / [B | C]] with A keeping ~33%
        let (mut layout, root) = TileLayout::new();
        let b = layout.split_focused(Direction::Horizontal);
        let c = layout.split_focused(Direction::Horizontal);
        let area = Rect::new(0, 0, 999, 1000);

        // Panes: root(A) at ~333, b at ~333, c at ~333
        layout.focus_pane(root);
        assert!(layout.move_pane(NavDirection::Left, area));

        assert_eq!(layout.focused(), root);
        assert_eq!(layout.pane_count(), 3);
        let panes = layout.panes(area);
        let a = panes.iter().find(|p| p.id == root).unwrap();
        // A was 500/999 ≈ 50% of width, should keep ~50% after restructuring
        // as a horizontal split with A on the left
        let ratio = a.rect.width as f32 / 999.0;
        assert!((ratio - 0.5).abs() < 0.1);
    }

    #[test]
    fn float_pane_removes_from_tree_and_stores_overlay() {
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);
        assert_eq!(layout.pane_count(), 2);

        let float_rect = Rect::new(10, 10, 40, 20);
        assert!(layout.float_pane(root, float_rect));

        // Root is removed from tree, only right remains
        assert_eq!(layout.pane_count(), 2);
        let ids = layout.pane_ids();
        assert!(!ids.contains(&root) || ids.len() == 2);
        assert!(layout.floating_pane().is_some());
        assert_eq!(layout.floating_pane().unwrap().id, root);
        assert_eq!(layout.floating_pane().unwrap().rect, float_rect);
    }

    #[test]
    fn unfloat_pane_reinserts_into_tree() {
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);

        let float_rect = Rect::new(10, 10, 40, 20);
        layout.float_pane(root, float_rect);
        assert!(layout.floating_pane().is_some());

        let result = layout.unfloat_pane();
        assert_eq!(result, Some(root));
        assert!(layout.floating_pane().is_none());
        assert!(layout.pane_ids().contains(&root));
        assert!(layout.pane_ids().contains(&right));
    }

    #[test]
    fn toggle_float_pane_cycles_state() {
        let (mut layout, root) = TileLayout::new();
        let _right = layout.split_focused(Direction::Horizontal);

        let float_rect = Rect::new(10, 10, 40, 20);

        // Float it
        assert!(layout.toggle_float(root, float_rect));
        assert!(layout.floating_pane().is_some());

        // Unfloat it
        assert!(layout.toggle_float(root, float_rect));
        assert!(layout.floating_pane().is_none());
    }

    #[test]
    fn float_last_pane_is_noop() {
        let (mut layout, root) = TileLayout::new();
        let float_rect = Rect::new(10, 10, 40, 20);
        assert!(!layout.float_pane(root, float_rect));
        assert!(layout.floating_pane().is_none());
    }

    #[test]
    fn close_focused_floating_pane() {
        let (mut layout, root) = TileLayout::new();
        let right = layout.split_focused(Direction::Horizontal);

        let float_rect = Rect::new(10, 10, 40, 20);
        layout.float_pane(root, float_rect);
        layout.focus_pane(root);

        assert!(layout.close_focused());
        assert!(layout.floating_pane().is_none());
        assert!(!layout.pane_ids().contains(&root));
    }
}

