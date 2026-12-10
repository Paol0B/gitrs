// To-do helpers (spec E1.13). Pure module: checked by scripts/selftest.mjs under Node.

// GitLab's wording: "<author> assigned you." / "The pipeline failed."
const BY_AUTHOR = {
  assigned: 'assigned you',
  review_requested: 'requested a review',
  mentioned: 'mentioned you',
  directly_addressed: 'mentioned you',
  marked: 'added a to-do item',
  approval_required: 'set you as an approver',
  review_submitted: 'reviewed your merge request',
};
const BY_SELF = { assigned: 'assigned to yourself', review_requested: 'requested a review from yourself' };
const NO_AUTHOR = { build_failed: 'The pipeline failed', unmergeable: 'Could not merge' };

// {author, text}: author is null for actions GitLab words without one.
export function todoAction(todo, userId) {
  const a = todo.action_name;
  if (NO_AUTHOR[a]) return { author: null, text: NO_AUTHOR[a] };
  const self = Boolean(todo.author && todo.author.id === userId);
  return {
    author: self ? 'You' : (todo.author && todo.author.name) || 'Someone',
    text: (self && BY_SELF[a]) || BY_AUTHOR[a] || String(a || '').replace(/_/g, ' '),
  };
}

export const TODO_ACTION_FILTERS = [
  { value: 'assigned', text: 'Assigned' },
  { value: 'mentioned', text: 'Mentioned' },
  { value: 'directly_addressed', text: 'Directly addressed' },
  { value: 'review_requested', text: 'Review requested' },
  { value: 'marked', text: 'Added' },
  { value: 'build_failed', text: 'Pipelines' },
  { value: 'unmergeable', text: 'Could not merge' },
  { value: 'approval_required', text: 'Approval required' },
  { value: 'review_submitted', text: 'Review submitted' },
];

// Snooze presets in the browser's local time; the API gets the resulting instant.
export function snoozeUntil(preset, now = new Date()) {
  const d = new Date(now.getTime());
  switch (preset) {
    case 'hour':
      return new Date(now.getTime() + 3600e3);
    case 'today':
      d.setHours(17, 0, 0, 0);
      return d > now ? d : new Date(now.getTime() + 4 * 3600e3);
    case 'tomorrow':
      d.setDate(d.getDate() + 1);
      d.setHours(8, 0, 0, 0);
      return d;
    default:
      throw new Error(`unknown snooze preset: ${preset}`);
  }
}
