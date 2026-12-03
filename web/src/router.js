import Vue from 'vue';
import VueRouter from 'vue-router';
import { onUnauthorized } from './api';
import { loadSession, session } from './session';

Vue.use(VueRouter);

const views = import.meta.glob('./views/**/*.vue');
const v = (name) => views[`./views/${name}.vue`];
const P = (path, component, meta = {}, props) => ({ path, component: v(`project/${component}`), meta, props });

// Breadcrumb metadata: `crumb` (+ `crumbPath`, relative to the project or absolute) and `detail(route)`.
const repo = { crumb: 'Repository', crumbPath: (p) => `/-/tree/${encodeURIComponent(p.default_branch || '')}` };
const settings = (detail, access = 40) => ({ access, crumb: 'Settings', crumbPath: '/-/settings/general', detail: () => detail });
const sub = (crumb, crumbPath, detail, extra = {}) => ({ crumb, crumbPath, detail, ...extra });

const routes = [
  { path: '/', redirect: () => (session.user ? '/dashboard/projects' : '/explore/projects') },
  { path: '/users/sign_in', component: v('auth/SignIn'), meta: { bare: true } },
  { path: '/users/sign_up', component: v('auth/SignUp'), meta: { bare: true } },
  { path: '/users/enroll/:token', component: v('auth/Enroll'), meta: { bare: true } },
  { path: '/dashboard', redirect: '/dashboard/projects' },
  { path: '/dashboard/projects', component: v('dashboard/ProjectList'), props: { mode: 'dashboard' }, meta: { auth: true, crumb: 'Projects' } },
  { path: '/explore', redirect: '/explore/projects' },
  { path: '/explore/projects', component: v('dashboard/ProjectList'), props: { mode: 'explore' }, meta: { crumb: 'Explore projects' } },
  { path: '/projects/new', component: v('dashboard/NewProject'), meta: { auth: true, crumb: 'New project' } },
  { path: '/dashboard/todos', component: v('dashboard/Todos'), meta: { auth: true, crumb: 'To-Do List' } },
  { path: '/search', component: v('dashboard/Search'), meta: { crumb: 'Search' } },
  { path: '/-/user_settings', redirect: '/-/user_settings/profile' },
  { path: '/-/user_settings/profile', component: v('user_settings/Profile'), meta: { auth: true, crumb: 'Profile' } },
  { path: '/-/user_settings/preferences', component: v('user_settings/Preferences'), meta: { auth: true, crumb: 'Preferences' } },
  { path: '/-/user_settings/personal_access_tokens', component: v('user_settings/Tokens'), meta: { auth: true, crumb: 'Access tokens' } },
  // Exists only with mcp.enabled (the session says so).
  { path: '/-/user_settings/mcp', component: () => v(session.mcpEnabled ? 'user_settings/Mcp' : 'NotFound')(), meta: { auth: true, crumb: 'MCP' } },
  { path: '/-/user_settings/security', component: v('user_settings/Security'), meta: { auth: true, crumb: 'Password and authentication' } },
  { path: '/admin', redirect: '/admin/users' },
  { path: '/admin/users', component: v('admin/Users'), meta: { auth: true, admin: true, crumb: 'Users' } },
  { path: '/admin/runners', component: v('admin/Runners'), meta: { auth: true, admin: true, crumb: 'Runners' } },
  { path: '/admin/settings', component: v('admin/Settings'), meta: { auth: true, admin: true, crumb: 'Settings' } },
  { path: '/:user', component: v('dashboard/UserPage'), meta: { detail: (r) => r.params.user } },
  {
    path: '/:namespace/:project',
    component: v('project/Layout'),
    meta: { project: true },
    children: [
      P('', 'Overview'),
      P('-/tree/:refpath(.*)', 'Tree', repo),
      P('-/blob/:refpath(.*)', 'Blob', repo),
      P('-/blame/:refpath(.*)', 'Blame', repo),
      P('-/new/:refpath(.*)', 'FileEditor', { ...repo, access: 30, detail: () => 'New file' }),
      P('-/edit/:refpath(.*)', 'FileEditor', { ...repo, access: 30, detail: () => 'Edit file' }),
      P('-/commits/:refpath(.*)?', 'Commits', { crumb: 'Commits' }),
      P('-/commit/:sha', 'Commit', sub('Commits', (p) => `/-/commits/${encodeURIComponent(p.default_branch || '')}`, (r) => r.params.sha.slice(0, 8))),
      P('-/compare/:spec(.+)?', 'Compare', { crumb: 'Compare revisions', crumbPath: '/-/compare' }),
      P('-/branches', 'Branches', { crumb: 'Branches' }),
      P('-/tags', 'Tags', { crumb: 'Tags' }),
      P('-/issues', 'Issues', { feature: 'issues', crumb: 'Issues' }),
      P('-/issues/new', 'IssueNew', sub('Issues', '/-/issues', () => 'New', { feature: 'issues', participate: true })),
      P('-/issues/:iid(\\d+)', 'Issue', sub('Issues', '/-/issues', (r) => `#${r.params.iid}`, { feature: 'issues' })),
      P('-/labels', 'Labels', { crumb: 'Labels' }),
      P('-/milestones', 'Milestones', { crumb: 'Milestones' }),
      P('-/milestones/:id(\\d+)', 'Milestone', sub('Milestones', '/-/milestones', () => 'Milestone')),
      P('-/merge_requests', 'MergeRequests', { feature: 'mrs', crumb: 'Merge requests' }),
      P('-/merge_requests/new', 'MergeRequestNew', sub('Merge requests', '/-/merge_requests', () => 'New', { feature: 'mrs', access: 30 })),
      P('-/merge_requests/:iid(\\d+)/:tab(commits|diffs|pipelines)?', 'MergeRequest', sub('Merge requests', '/-/merge_requests', (r) => `!${r.params.iid}`, { feature: 'mrs' })),
      P('-/pipelines', 'Pipelines', { crumb: 'Pipelines' }),
      P('-/pipelines/new', 'PipelineNew', sub('Pipelines', '/-/pipelines', () => 'Run pipeline', { access: 30 })),
      P('-/pipelines/:id(\\d+)', 'Pipeline', sub('Pipelines', '/-/pipelines', (r) => `#${r.params.id}`)),
      P('-/jobs', 'Jobs', { crumb: 'Jobs' }),
      P('-/jobs/:id(\\d+)', 'Job', sub('Jobs', '/-/jobs', (r) => `#${r.params.id}`)),
      P('-/releases', 'Releases', { crumb: 'Releases' }),
      P('-/releases/new', 'ReleaseForm', sub('Releases', '/-/releases', () => 'New release', { access: 30 })),
      P('-/releases/:tag(.+)/edit', 'ReleaseForm', sub('Releases', '/-/releases', (r) => `Edit ${r.params.tag}`, { access: 30 })),
      P('-/project_members', 'settings/Members', { crumb: 'Members' }),
      P('-/settings', 'settings/General', settings('General')),
      P('-/settings/general', 'settings/General', settings('General')),
      { path: '-/settings/members', redirect: (to) => to.path.replace(/\/-\/settings\/members$/, '/-/project_members') },
      P('-/settings/repository', 'settings/Repository', settings('Repository')),
      P('-/settings/ci_cd', 'settings/CiCd', settings('CI/CD')),
      P('-/hooks', 'settings/Hooks', settings('Webhooks')),
      { path: '*', component: v('NotFound') },
    ],
  },
  { path: '*', component: v('NotFound') },
];

const router = new VueRouter({
  mode: 'history',
  routes,
  scrollBehavior(to, from, saved) {
    if (saved) return saved;
    if (to.hash) return { selector: `#${CSS.escape(to.hash.slice(1))}` };
    if (to.path === from.path) return undefined;
    return { x: 0, y: 0 };
  },
});

export const signInRoute = (redirect) => ({ path: '/users/sign_in', query: { redirect } });

let pending = null;
router.beforeEach((to, from, next) => {
  pending = to.fullPath;
  if (to.matched.some((r) => r.meta.auth) && !session.user) return next(signInRoute(to.fullPath));
  if (to.matched.some((r) => r.meta.admin) && !session.user.is_admin) return next('/');
  return next();
});

// After an upgrade the old lazy chunks are gone: load the target page from the server instead.
router.onError((err) => {
  if (pending && /dynamically imported module|Importing a module script failed/i.test(err && err.message)) window.location.assign(pending);
});

// 401 from the API: the session expired, or an anonymous user tried an action that needs login.
// Anonymous page loads are sent to sign-in by the route guard and the project layout instead.
onUnauthorized((method) => {
  if (!session.user && method === 'GET') return;
  const cur = router.currentRoute;
  loadSession()
    .catch(() => {})
    .then(() => {
      if (cur.path !== '/users/sign_in') router.push(signInRoute(cur.fullPath)).catch(() => {});
    });
});

export default router;
