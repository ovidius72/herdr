# mPane Features Plan: Swap, Move, Float, and Scoped Last-Pane

## Overview

Four pane manipulation features for the herdr terminal multiplexer. All operate on the existing BSP tree layout (`src/layout.rs`) and follow herdr's architecture principles: pure state mutations in `actions.rs`, separated layout logic in `layout.rs`, and UI wiring in `input/`.

**Total estimate**: ~12-15 files, ~400-600 lines of production code + tests.

---

## SWAP: Swap Two Pane Positions

### Description

Swap the visual positions of two panes in the BSP tree. The panes exchange their leaf positions, so their on-screen rects swap. All process state, terminal runtime, PaneState, scrollback, and agent labels stay with the `PaneId` — only the layout position changes.

**Why swap instead of tree-restructuring move**: The BSP tree's `remove_pane` collapses parent splits. True tree-restructuring would require re-inserting a pane at an arbitrary leaf, which is much more complex. Swapping two leaf `PaneId` values is O(n) and zero-risk: both panes already exist, nothing is removed or created.

### Constraints

- Both panes must be in the same tab
- Swapping a pane with itself is a no-op
- Focus stays on the originally focused pane (or moves with it? — decision: focus stays on the active pane, which now occupies the target's visual position)
- Public pane numbers (`1-1`, `1-2`) stay with the `PaneId`, so labels remain consistent

### Implementation Tasks

**SWAP-1: Add `swap_panes` to `TileLayout` in `src/layout.rs`**

```
- fn swap_panes(&mut self, a: PaneId, b: PaneId)
- Private helper fn swap_nodes(node: &mut Node, a: PaneId, b: PaneId) that walks the tree
- Validate both PaneIds exist in tree and are different
- No-op if self-swap or invalid ids
```

**SWAP-2: Add `swap_panes` to `Tab` in `src/workspace/tab.rs`**

```
- pub fn swap_panes(&mut self, a: PaneId, b: PaneId) -> bool
- Delegates to self.layout.swap_panes(a, b)
- Returns true if swap happened
- If either pane is the root_pane, update self.root_pane accordingly
- No PaneState changes needed (both panes already exist)
```

**SWAP-3: Add `swap_panes` proxy to `Workspace` in `src/workspace.rs`**

```
- pub(crate) fn swap_panes(&mut self, a: PaneId, b: PaneId) -> bool
- Finds the tab containing pane a (and verify pane b is in same tab)
- Delegates to tab.swap_panes(a, b)
- Returns false if panes are in different tabs
```

**SWAP-4: Add swap actions to `AppState` in `src/app/actions.rs`**

```
- fn swap_focused_with(&mut self, target_pane: PaneId) -> bool
  — Resolves active workspace/tab, calls workspace.swap_panes(focused, target)
  — Updates previous_pane_focus if focus moved
  — Calls mark_session_dirty()
- fn swap_pane_direction(&mut self, direction: NavDirection) -> bool
  — Finds neighbor via find_in_direction in current tab's PaneInfo list
  — Calls swap_focused_with(neighbor)
```

**SWAP-5: Add `NavigateAction` variants in `src/app/input/navigate.rs`**

```
- Variants: SwapPaneLeft, SwapPaneRight, SwapPaneUp, SwapPaneDown
- Wire in execute_navigate_action_in_context() to call state.swap_pane_direction()
- Add to action_for_key() mapping table
```

**SWAP-6: Add keybinding fields in `src/config/keybinds.rs`**

```
- Add to Keybinds struct: swap_pane_left/right/up/down: ActionKeybinds
- Add parsing in keys field initialization
- Add default bindings (unset by default — commented out in default config)
```

**SWAP-7: Add config fields in `src/config/model.rs`**

```
- Add swap_pane_left/right/up/down to KeysConfig struct
- Derive Default (leave empty/unset)
```

**SWAP-8: Add tests in `src/app/actions.rs` test module**

```
- test_swap_panes_in_tab: split two panes, swap them, verify PaneIds exchanged
- test_swap_self_is_noop: swap same pane, verify no change
- test_swap_different_tabs_rejected: panes in different tabs, assert returns false
- test_swap_pane_direction_finds_neighbor: split 3 panes, move_focused_left swaps with correct neighbor
```

**SWAP-9: Add layout-level tests in `src/layout.rs` test module**

```
- test_swap_tree_structure: verify tree structure after swap
- test_swap_focus_preserved: verify focused pane id doesn't change
```

---

## MOVE: Move Pane in a Direction

### Description

Move the focused pane in a cardinal direction (left, right, up, down). **V1 implementation uses swap** — moving pane A left finds the nearest left neighbor via `find_in_direction` and swaps positions. This is intuitive for users and requires zero tree restructuring.

### Rationale

True tree-restructuring move (removing a pane from its current branch and inserting it as a new split at the target location) is significantly more complex. It would require:

- Tracking the removed pane's original position for re-insertion
- Finding the correct insertion point in the target region
- Creating new Split nodes as needed
- Handling edge cases (moving to a leaf that can be split)

The swap-based move covers ~95% of user intent: "I want this pane where that pane is." If users need finer control, the swap+resize combination already works.

### Implementation Tasks

**MOVE-1: Add `move_pane_direction` to `AppState` in `src/app/actions.rs`**

```
- fn move_pane_direction(&mut self, direction: NavDirection) -> bool
- Compute current tab's PaneInfo vec from layout
- Find neighbor via find_in_direction(focused_info, direction, all_infos)
- If neighbor found, call swap_focused_with(neighbor)
- If no neighbor, no-op
```

**MOVE-2: Add `NavigateAction` variants in `src/app/input/navigate.rs`**

```
- Variants: MovePaneLeft, MovePaneRight, MovePaneUp, MovePaneDown
- Wire to state.move_pane_direction()
- Add to action_for_key() mapping
```

**MOVE-3: Add keybinding fields in `src/config/keybinds.rs`**

```
- Add move_pane_left/right/up/down: ActionKeybinds
- Commented out by default (optional user configuration)
```

**MOVE-4: Add config fields in `src/config/model.rs`**

```
- Add move_pane_left/right/up/down to KeysConfig
```

**MOVE-5: Add tests in `src/app/actions.rs`**

```
- test_move_pane_left: split 3 panes left-to-right, move middle pane left, verify swap
- test_move_pane_edge_noop: move leftmost pane left, verify no change
- test_move_pane_direction_wraps: verify no crash when no neighbor exists
```

---

## FLOAT: Floating Pane Overlay

### Description

Toggle the focused pane between tiled layout mode and a floating overlay. When floating, the pane renders on top of the tiled layout at a user-positionable rectangle. Floating pane supports:

- Visual overlay (higher z-order than tiled panes)
- Drag to reposition (mouse on title/border area)
- Resize via border drag
- Double-click title to unfloat
- Toggle back to tiled via keybinding

### Data Model

```rust
// New struct in src/layout.rs
pub struct FloatInfo {
    pub pane_id: PaneId,
    /// Current floating position and size (in terminal cells)
    pub rect: Rect,
    /// Saved focus and ratio for restoration
    pub original_focus: PaneId,
}
```

The `TileLayout` gains an `Option<FloatInfo>` field. When `Some`, the floating pane is excluded from the BSP tree's `panes()` output (it's rendered separately) but the pane still exists in `self.panes` (PaneState) and `terminal_runtimes`.

### Floating Rendering

The ui renderer draws:

1. Tiled panes (as normal)
2. Floating pane overlay (with border, title bar, shadow)

### Implementation Tasks

**FLOAT-1: Add `FloatInfo` and floating state to `TileLayout` in `src/layout.rs`**

```
- Add pub struct FloatInfo { pane_id, rect, original_focus }
- Add float: Option<FloatInfo> field to TileLayout
- Initialize in TileLayout::new() as None
```

**FLOAT-2: Add float/unfloat operations to `TileLayout` in `src/layout.rs`**

```
- fn float_pane(&mut self, pane_id: PaneId, tab_area: Rect) -> bool
  — If float is None and pane exists:
  — Store FloatInfo with pane_id and a default rect (e.g., 60% width, 60% height, centered)
  — Remove the pane from the tree (using existing remove_pane logic)
  — Return true
- fn unfloat(&mut self) -> bool
  — If float is Some:
  — Find the remaining panes in the tree
  — Pick a sibling (first remaining) and create a 50/50 split
  — Re-insert the floating pane into the tree
  — Set float = None
  — Return true
- fn is_floating(&self) -> bool
- fn floating_pane(&self) -> Option<PaneId>
- fn set_floating_rect(&mut self, rect: Rect) — for mouse drag resize
```

**FLOAT-3: Update `TileLayout::panes()` in `src/layout.rs`**

```
- After collecting tiled panes, if float is Some:
  — Emit a PaneInfo with is_floating=true and the float.rect
  — Mark is_focused based on whether the floating pane is the focused one
```

**FLOAT-4: Update `TileLayout` serialization support**

```
- FloatInfo needs Serialize/Deserialize
- Add float field to save/restore in TileLayout
```

**FLOAT-5: Add float operations to `Tab` in `src/workspace/tab.rs`**

```
- pub fn toggle_float(&mut self, tab_area: Rect) -> bool
  — If layout.is_floating(): unfloat, restore
  — Else: float the focused pane
- pub fn is_floating(&self) -> bool
  — Proxy to layout.is_floating()
- pub fn floating_pane_id(&self) -> Option<PaneId>
  — Proxy to layout.floating_pane()
- pub fn set_floating_rect(&mut self, rect: Rect)
  — Proxy to layout.set_floating_rect()
```

**FLOAT-6: Add toggle_float to `Workspace` in `src/workspace.rs`**

```
- pub(crate) fn toggle_float(&mut self, tab_area: Rect) -> bool
  — Delegates to active tab
```

**FLOAT-7: Add `toggle_float` action to `AppState` in `src/app/actions.rs`**

```
- fn toggle_float(&mut self, tab_area: Rect)
  — Resolves active workspace/tab
  — Calls workspace.toggle_float(tab_area)
  — If unfloating: ensure focus is set to a valid pane
  — If floating: focus stays on the floating pane
  — Mark_session_dirty()
```

**FLOAT-8: Add floating pane rendering in `src/ui.rs`**

```
- After drawing tiled panes:
  — If tab.is_floating() and float_rect exists:
  — Draw floating pane border (accent color, thicker border)
  — Draw pane content within float_rect
  — Ensure floating pane is rendered on top (ratatui paints in order, so draw last)
```

**FLOAT-9: Add floating pane mouse handling in `src/app/input/mouse.rs`**

```
- Click on floating pane border → focus floating pane
- Drag on floating pane border → resize floating pane (call set_floating_rect)
- Drag on floating pane title area → reposition floating pane
- Double-click on floating pane → unfloat
- Right-click on floating pane → context menu with float toggle
```

**FLOAT-10: Add `NavigateAction` and keybinding in `src/app/input/navigate.rs`**

```
- Variant: ToggleFloat
- Wire to state.toggle_float(tab_area)
- Add to action_for_key() mapping
```

**FLOAT-11: Add keybinding fields in `src/config/keybinds.rs` and `src/config/model.rs`**

```
- Add toggle_float: ActionKeybinds
- Default: commented out (e.g., toggle_float = "prefix+f")
```

**FLOAT-12: Update session persistence in `src/persist/snapshot.rs`**

```
- Ensure FloatInfo is serialized/deserialized in Tab/TileLayout
- Floating pane state persists across session restart
```

**FLOAT-13: Add tests**

```
- test_float_pane_basic: float a pane, verify it's removed from tree, verify float info
- test_float_then_unfloat: float and unfloat, verify original tree structure restored
- test_float_single_pane_noop: only one pane, float returns false
- test_float_set_rect: set position, verify stored
- test_float_serialization: verify save/restore preserves float state
- action test: test_toggle_float_floats_and_unfloats
```

---

## LAST-PANE: Scoped Back-and-Forth Navigation

### Description

Extend the existing `last_pane` feature (which is global) with workspace-scoped and tab-scoped variants. This lets users go back to the previous pane within a bounded context.

### Current State (already exists)

- `last_pane` (global) — `PaneFocusTarget { workspace_id, pane_id }` — stored in `AppState.previous_pane_focus: Option<PaneFocusTarget>`
- `cycle_pane_next/previous` — cycles through panes in current tab only
- See `src/app/actions.rs` lines ~1354-1375 for implementation

### What's New

Three scoped history stacks, each tracking focus changes within their scope:

| Scope | History Key | Behavior |
|-------|------------|----------|
| Global (rename existing) | single `Option` | Cross-workspace, cross-tab (existing, just rename) |
| Same-workspace | `HashMap<workspace_id, Vec<PaneFocusTarget>>` | Only records focus changes within the same workspace |
| Same-tab | `HashMap<tab_key, Vec<PaneFocusTarget>>` | Only records focus changes within the same tab |

### Implementation Tasks

**LP-1: Refactor focus history in `src/app/state.rs`**

```
- Rename previous_pane_focus → previous_pane_focus_global
- Add previous_pane_focus_workspace: HashMap<String, Vec<PaneFocusTarget>>
  — Key: workspace.id
  — Value: history stack (start with depth 1, Vec supports deeper later)
- Add previous_pane_focus_tab: HashMap<String, Vec<PaneFocusTarget>>
  — Key: format!("{}:{}", workspace.id, tab_idx)
  — Value: history stack
```

**LP-2: Update focus recording in `src/app/actions.rs`**

```
- record_pane_focus_change():
  — Push to global stack (existing behavior, now as Vec with depth 1)
  — If target workspace == previous workspace: push to workspace stack
  — If target workspace+tab == previous workspace+tab: push to tab stack
- record_pane_focus_after_navigation(): update similarly
- Helper: fn push_focus_history(state: &mut AppState, from: Option<PaneFocusTarget>, to: &PaneFocusTarget)
```

**LP-3: Add scoped last_pane actions in `src/app/actions.rs`**

```
- Rename existing last_pane() → last_pane_global()
- New: fn last_pane_in_workspace(&mut self)
  — Get current ws_idx
  — Pop from previous_pane_focus_workspace[ws_id]
  — Focus target if found, push current to stacks
- New: fn last_pane_in_tab(&mut self)
  — Get current ws_idx + tab_idx
  — Pop from previous_pane_focus_tab[key]
  — Focus target if found, push current to stacks
```

**LP-4: Add `NavigateAction` variants in `src/app/input/navigate.rs`**

```
- Variants: LastPaneInWorkspace, LastPaneInTab
- Wire to state.last_pane_in_workspace() and state.last_pane_in_tab()
- Add to action_for_key() mapping
```

**LP-5: Add keybinding fields in `src/config/keybinds.rs`**

```
- Add last_pane_in_workspace: ActionKeybinds
- Add last_pane_in_tab: ActionKeybinds
```

**LP-6: Add config fields in `src/config/model.rs`**

```
- Add last_pane_in_workspace, last_pane_in_tab to KeysConfig
```

**LP-7: Rename existing `last_pane` config field in `src/config/keybinds.rs`**

```
- The existing config field is already "last_pane" — leave as-is (it maps to the global behavior)
- The new fields are additional
- Note for users: existing last_pane bindings continue to work (global)
```

**LP-8: Add tests in `src/app/actions.rs` test module**

```
- test_last_pane_globally_jumps_workspaces: existing test, just rename
- test_last_pane_in_workspace_stays_in_workspace:
  — Create workspace A with two panes, workspace B with one pane
  — Focus workspace A pane 1, then workspace B, then workspace A pane 2
  — last_pane_in_workspace goes to workspace A pane 1 (ignores B)
- test_last_pane_in_tab_stays_in_tab:
  — Create workspace with two tabs, each with 2 panes
  — Navigate within tab 1 between panes
  — last_pane_in_tab stays in tab 1
- test_last_pane_in_tab_doesnt_cross_tabs:
  — Switch tab, navigate, then last_pane_in_tab — verify no-op (empty history for new tab)
```

---

## Dependency Graph Between Features

```
SWAP ────► MOVE (MOVE uses SWAP internally)
              │
FLOAT (independent — separate layout state)
              │
LAST-PANE (independent — separate focus tracking state)
```

MOVE depends on SWAP (swap-based implementation). FLOAT and LAST-PANE are independent of each other and of SWAP/MOVE. All four can be implemented in any order, though SWAP first gives MOVE for free.

---

## Files Changed Summary

| File | SWAP | MOVE | FLOAT | LP | Total |
|------|------|------|-------|----|-------|
| `src/layout.rs` | +20 | — | +120 | — | +140 |
| `src/workspace/tab.rs` | +10 | — | +30 | — | +40 |
| `src/workspace.rs` | +15 | — | +8 | — | +23 |
| `src/app/state.rs` | — | — | +5 | +25 | +30 |
| `src/app/actions.rs` | +30 | +15 | +20 | +40 | +105 |
| `src/app/input/navigate.rs` | +20 | +20 | +5 | +10 | +55 |
| `src/app/input/mouse.rs` | — | — | +40 | — | +40 |
| `src/config/keybinds.rs` | +12 | +12 | +3 | +6 | +33 |
| `src/config/model.rs` | +4 | +4 | +1 | +2 | +11 |
| `src/ui.rs` | — | — | +30 | — | +30 |
| `src/persist/snapshot.rs` | — | — | +3 | — | +3 |
| Tests | +40 | +15 | +40 | +40 | +135 |
| **Total** | **+151** | **+66** | **+305** | **+123** | **+645** |
