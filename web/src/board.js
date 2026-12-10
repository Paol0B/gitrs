// Issue board logic (spec E1.12): columns, the issue query of each column, and what moving a card
// sends to the API. Pure module: checked by scripts/selftest.mjs under Node.

const NONE_ANY = ['None', 'Any'];
const labelLists = (board) => (board.lists || []).filter((l) => l.list_type === 'label' && l.label);

export const listTitle = (col) =>
  ({ backlog: 'Open', closed: 'Closed', label: col.label?.name, assignee: col.assignee?.name || col.assignee?.username, milestone: col.milestone?.title })[col.list_type] || '';

// Open (unless hidden), the stored lists by position, Closed (unless hidden).
export function boardColumns(board) {
  const lists = [...(board.lists || [])].sort((a, b) => a.position - b.position || a.id - b.id);
  return [!board.hide_backlog_list && { id: 'open', list_type: 'backlog' }, ...lists, !board.hide_closed_list && { id: 'closed', list_type: 'closed' }]
    .filter(Boolean)
    .map((c) => ({ ...c, title: listTitle(c) }));
}

// GET P/issues query of a column, combined with the filter bar's query. null: nothing can match.
export function listQuery(col, board, filters = {}) {
  const q = { ...filters, state: col.list_type === 'closed' ? 'closed' : 'opened', order_by: 'relative_position', sort: 'asc' };
  const add = (key, v) => {
    q[key] = q[key] ? `${q[key]},${v}` : v;
  };
  if (col.list_type === 'backlog') {
    // shortcut: "Label != None/Any" can't be combined with the Open list's exclusions; the filter wins.
    if (!NONE_ANY.includes(q['not[labels]'])) labelLists(board).forEach((l) => add('not[labels]', l.label.name));
  } else if (col.list_type === 'label') {
    if (q.labels === 'None') return null;
    if (q.labels === 'Any') delete q.labels;
    add('labels', col.label.name);
  } else if (col.list_type === 'assignee') {
    add('assignee_username', col.assignee.username);
  } else if (col.list_type === 'milestone') {
    if (q.milestone && q.milestone !== 'Any' && q.milestone !== col.milestone.title) return null;
    q.milestone = col.milestone.title;
  }
  return q;
}

// PUT P/issues/:iid body for moving `issue` between columns (null within a column), like GitLab:
// entering a label list adds its label and leaving one removes it; Open and Closed drop every
// label of the board's lists; Closed closes, leaving Closed reopens; assignee and milestone lists set
// their field, and moving back to Open clears it.
export function movePayload(issue, from, to, board) {
  if (from.id === to.id) return null;
  const body = {};
  if (to.list_type === 'closed') body.state_event = 'close';
  if (from.list_type === 'closed') body.state_event = 'reopen';
  const fixed = to.list_type === 'backlog' || to.list_type === 'closed';
  const boardLabels = labelLists(board).map((l) => l.label.name);
  const remove = fixed ? (issue.labels || []).filter((n) => boardLabels.includes(n)) : from.list_type === 'label' ? [from.label.name] : [];
  if (remove.length) body.remove_labels = remove.join(',');
  if (to.list_type === 'label') body.add_labels = to.label.name;
  const ids = (issue.assignees || []).map((a) => a.id);
  const without = ids.filter((id) => id !== from.assignee?.id);
  if (to.list_type === 'assignee') body.assignee_ids = [...new Set([...without, to.assignee.id])];
  else if (from.list_type === 'assignee' && to.list_type === 'backlog') body.assignee_ids = without;
  if (to.list_type === 'milestone') body.milestone_id = to.milestone.id;
  else if (from.list_type === 'milestone' && to.list_type === 'backlog') body.milestone_id = 0;
  return body;
}

// PUT P/issues/:iid/reorder body for the card at `index` of `items` (the list after the move):
// move_before_id is the issue above it, move_after_id the one below. null: no neighbours.
export function reorderIds(items, index) {
  const above = items[index - 1];
  const below = items[index + 1];
  if (!above && !below) return null;
  const body = {};
  if (above) body.move_before_id = above.id;
  if (below) body.move_after_id = below.id;
  return body;
}

// New issue created from a column: it inherits the column's label, assignee or milestone.
export function newIssueBody(col, title) {
  const body = { title };
  if (col.list_type === 'label') body.labels = col.label.name;
  if (col.list_type === 'assignee') body.assignee_ids = [col.assignee.id];
  if (col.list_type === 'milestone') body.milestone_id = col.milestone.id;
  return body;
}
