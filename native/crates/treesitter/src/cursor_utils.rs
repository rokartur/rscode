//! Two cursors walked in step over a tree and its edited copy, ported from cursorUtils.ts. A step that one
//! cursor can take and the other cannot means the trees are out of sync, an `Err`.

use tree_sitter::{Node, Tree, TreeCursor};

#[derive(Debug)]
pub struct OutOfSync;

pub fn goto_next_sibling(
    new_cursor: &mut TreeCursor,
    old_cursor: &mut TreeCursor,
) -> Result<bool, OutOfSync> {
    let n = new_cursor.goto_next_sibling();
    let o = old_cursor.goto_next_sibling();
    if n != o {
        return Err(OutOfSync);
    }
    Ok(n && o)
}

pub fn goto_parent(
    new_cursor: &mut TreeCursor,
    old_cursor: &mut TreeCursor,
) -> Result<bool, OutOfSync> {
    let n = new_cursor.goto_parent();
    let o = old_cursor.goto_parent();
    if n != o {
        return Err(OutOfSync);
    }
    Ok(n && o)
}

pub fn goto_nth_child(
    new_cursor: &mut TreeCursor,
    old_cursor: &mut TreeCursor,
    index: usize,
) -> Result<bool, OutOfSync> {
    let n = new_cursor.goto_first_child();
    let o = old_cursor.goto_first_child();
    if n != o {
        return Err(OutOfSync);
    }
    if index == 0 {
        return Ok(n && o);
    }
    for _ in 1..=index {
        let nn = new_cursor.goto_next_sibling();
        let oo = old_cursor.goto_next_sibling();
        if nn != oo {
            return Err(OutOfSync);
        }
        if !nn || !oo {
            return Ok(false);
        }
    }
    Ok(n && o)
}

pub fn next_sibling_or_parent_sibling(
    new_cursor: &mut TreeCursor,
    old_cursor: &mut TreeCursor,
) -> Result<bool, OutOfSync> {
    loop {
        if new_cursor.node().next_sibling().is_some() {
            return goto_next_sibling(new_cursor, old_cursor);
        }
        if new_cursor.node().parent().is_some() {
            goto_parent(new_cursor, old_cursor)?;
        }
        let node = new_cursor.node();
        if node.next_sibling().is_none() && node.parent().is_none() {
            return Ok(false);
        }
    }
}

/// The nearest node before the cursor's node that ends at or before it starts.
pub fn get_closest_previous_nodes<'tree>(
    cursor: &TreeCursor<'tree>,
    tree: &'tree Tree,
) -> Option<Node<'tree>> {
    let mut find_prev = tree.walk();
    find_prev.reset_to(cursor);

    let starting_node = cursor.node();
    loop {
        let current = find_prev.node();
        if current.prev_sibling().is_some() && current.end_byte() != current.start_byte() {
            find_prev.goto_previous_sibling();
        } else {
            while find_prev.node().prev_sibling().is_none() && find_prev.node().parent().is_some() {
                find_prev.goto_parent();
            }
            find_prev.goto_previous_sibling();
        }
        let current = find_prev.node();
        if !(current.end_byte() > starting_node.start_byte()
            && (current.parent().is_some() || current.prev_sibling().is_some())
            && current.id() != starting_node.id())
        {
            break;
        }
    }

    let current = find_prev.node();
    (current.id() != starting_node.id() && current.end_byte() <= starting_node.start_byte())
        .then_some(current)
}
