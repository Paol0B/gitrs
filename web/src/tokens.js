import { api } from './api';
import FilterToken from './components/FilterToken.vue';
import { emojis } from './emojis';
import { TOKEN_TITLES } from './filters';
import { projectApi } from './utils';

const OPERATORS = [
  { value: '=', description: 'is' },
  { value: '!=', description: 'is not' },
];

// Token configs of the issue and merge request filter bar (FilterBar `tokens`, spec E1.11).
// `labels()` returns the project's labels. Without a project (dashboard) users come from /users,
// and labels and milestones are typed in: there is no list to suggest from.
export function issuableTokens({ project = null, isMr = false, labels = () => [] }) {
  let milestones = null;
  const t = (type, icon, extra) => ({ type, icon, title: TOKEN_TITLES[type], token: FilterToken, operators: OPERATORS, ...extra });
  const own = (fetch) => (project ? { fetch } : { freeText: true });
  const match = (term) => (s) => s.toLowerCase().includes(term.toLowerCase());

  const users = async (term) => {
    const list = project
      ? await api.get(projectApi(project, '/members/all'), { query: term, per_page: 20 })
      : await api.get('/users', { search: term, per_page: 20, active: true });
    return list.map((u) => ({ value: u.username, title: u.username, hint: u.name }));
  };
  const labelOptions = (term) =>
    labels()
      .filter((l) => match(term)(l.name))
      .slice(0, 20)
      .map((l) => ({ value: l.name, title: l.name }));
  // Closed milestones are selectable too (marked).
  const milestoneOptions = async (term) => {
    if (!milestones) milestones = await api.all(projectApi(project, '/milestones'), { include_ancestors: true });
    return milestones
      .filter((m) => match(term)(m.title))
      .slice(0, 20)
      .map((m) => ({ value: m.title, title: m.title, hint: m.state === 'closed' ? 'closed' : '' }));
  };
  const emojiOptions = async (term) =>
    (await emojis())
      .filter((e) => match(term)(e.name))
      .slice(0, 20)
      .map((e) => ({ value: e.name, title: e.name, emoji: e.emoji }));

  return [
    t('author', 'pencil', { unique: true, fetch: users }),
    t('assignee', 'user', { defaults: ['None', 'Any'], fetch: users }),
    isMr && t('reviewer', 'review-list', { unique: true, operators: [OPERATORS[0]], fetch: users }),
    t('label', 'labels', { defaults: ['None', 'Any'], ...own(labelOptions) }),
    t('milestone', 'milestone', { unique: true, defaults: ['None', 'Any', 'Upcoming', 'Started'], ...own(milestoneOptions) }),
    t('reaction', 'thumb-up', { unique: true, defaults: ['None', 'Any'], fetch: emojiOptions }),
  ].filter(Boolean);
}
