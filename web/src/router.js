import Vue from 'vue';
import VueRouter from 'vue-router';
import { onUnauthorized } from './api';
import { GROUP_ROUTE, PROJECT_ROUTE } from './paths';
import { loadSession, session } from './session';
import { wikiTitle } from './wiki';

Vue.use(VueRouter);

const views = import.meta.glob('./views/**/*.vue');
const v = (name) => views[`./views/${name}.vue`];
const R = (path, component, meta = {}, props) => ({ path, component: v(component), meta, props });
const P = (path, component, meta, props) => R(path, `project/${component}`, meta, props);

// Breadcrumb metadata: `crumb` (+ `crumbPath`, relative to the project or group, else absolute) and `detail(route)`.
const repo = { crumb: 'Repository', crumbPath: (p) => `/-/tree/${encodeURIComponent(p.default_branch || '')}` };
const settings = (detail, access = 40) => ({ access, crumb: 'Settings', crumbPath: '/-/settings/general', detail: () => detail });
const sub = (crumb, crumbPath, detail, extra = {}) => ({ crumb, crumbPath, detail, ...extra });
const wiki = (detail, extra) => sub('Wiki', '/-/wikis/home', detail, extra);
// Snippet pages: personal under /-/, or in a project (its layout passes `project`).
const snippetRoutes = (prefix, newMeta) => [
  R(`${prefix}snippets`, 'snippets/List', { crumb: 'Snippets' }),
  R(`${prefix}snippets/new`, 'snippets/Form', sub('Snippets', '/-/snippets', () => 'New', newMeta)),
  R(`${prefix}snippets/:id(\\d+)`, 'snippets/Show', sub('Snippets', '/-/snippets', (r) => `$${r.params.id}`)),
  R(`${prefix}snippets/:id(\\d+)/edit`, 'snippets/Form', sub('Snippets', '/-/snippets', (r) => `Edit $${r.params.id}`, { auth: true })),
];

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
  { path: '/dashboard/issues', component: v('dashboard/Issues'), meta: { auth: true, crumb: 'Issues' } },
  { path: '/dashboard/merge_requests', component: v('dashboard/MergeRequests'), meta: { auth: true, crumb: 'Merge requests' } },
  { path: '/dashboard/groups', component: v('dashboard/Groups'), meta: { auth: true, crumb: 'Groups' } },
  { path: '/groups', redirect: '/dashboard/groups' },
  { path: '/groups/new', component: v('group/New'), meta: { auth: true, crumb: 'New group' } },
  ...snippetRoutes('/-/', { auth: true }),
  { path: '/search', component: v('dashboard/Search'), meta: { crumb: 'Search' } },
  { path: '/-/user_settings', redirect: '/-/user_settings/profile' },
  { path: '/-/user_settings/profile', component: v('user_settings/Profile'), meta: { auth: true, crumb: 'Profile' } },
  { path: '/-/user_settings/emails', component: v('user_settings/Emails'), meta: { auth: true, crumb: 'Emails' } },
  { path: '/-/user_settings/preferences', component: v('user_settings/Preferences'), meta: { auth: true, crumb: 'Preferences' } },
  { path: '/-/user_settings/personal_access_tokens', component: v('user_settings/Tokens'), meta: { auth: true, crumb: 'Access tokens' } },
  // Exists only with mcp.enabled (the session says so).
  { path: '/-/user_settings/mcp', component: () => v(session.mcpEnabled ? 'user_settings/Mcp' : 'NotFound')(), meta: { auth: true, crumb: 'MCP' } },
  { path: '/-/user_settings/security', component: v('user_settings/Security'), meta: { auth: true, crumb: 'Password and authentication' } },
  { path: '/-/user_settings/ssh_keys', component: v('user_settings/SshKeys'), meta: { auth: true, crumb: 'SSH keys' } },
  { path: '/-/user_settings/gpg_keys', component: v('user_settings/GpgKeys'), meta: { auth: true, crumb: 'GPG keys' } },
  { path: '/admin', redirect: '/admin/users' },
  { path: '/admin/users', component: v('admin/Users'), meta: { auth: true, admin: true, crumb: 'Users' } },
  { path: '/admin/runners', component: v('admin/Runners'), meta: { auth: true, admin: true, crumb: 'Runners' } },
  { path: '/admin/settings', component: v('admin/Settings'), meta: { auth: true, admin: true, crumb: 'Settings' } },
  {
    path: GROUP_ROUTE,
    component: v('group/Layout'),
    meta: { group: true },
    children: [
      R('', 'group/Overview'),
      R('-/issues', 'project/Issues', { crumb: 'Issues' }),
      R('-/merge_requests', 'project/MergeRequests', { crumb: 'Merge requests' }),
      R('-/milestones', 'project/Milestones', { crumb: 'Milestones' }),
      R('-/milestones/:iid(\\d+)', 'project/Milestone', sub('Milestones', '/-/milestones', () => 'Milestone')),
      R('-/labels', 'project/Labels', { crumb: 'Labels' }),
      R('-/group_members', 'project/settings/Members', { crumb: 'Members' }),
      { path: '-/settings', redirect: (to) => `${to.path}/general` },
      R('-/settings/general', 'group/Settings', settings('General', 50)),
      R('-/settings/ci_cd', 'project/settings/CiCd', settings('CI/CD')),
      { path: '*', component: v('NotFound') },
    ],
  },
  { path: '/:user', component: v('dashboard/UserPage'), meta: { detail: (r) => r.params.user } },
  {
    path: PROJECT_ROUTE,
    component: v('project/Layout'),
    meta: { project: true },
    children: [
      P('', 'Overview'),
      P('-/tree/:refpath(.*)', 'Tree', { ...repo, fileTree: true }),
      P('-/blob/:refpath(.*)', 'Blob', { ...repo, fileTree: true }),
      P('-/blame/:refpath(.*)', 'Blame', { ...repo, fileTree: true }),
      P('-/new/:refpath(.*)', 'FileEditor', { ...repo, access: 30, detail: () => 'New file' }),
      P('-/edit/:refpath(.*)', 'FileEditor', { ...repo, access: 30, detail: () => 'Edit file' }),
      P('-/commits/:refpath(.*)?', 'Commits', { crumb: 'Commits' }),
      P('-/commit/:sha', 'Commit', sub('Commits', (p) => `/-/commits/${encodeURIComponent(p.default_branch || '')}`, (r) => r.params.sha.slice(0, 8))),
      P('-/compare/:spec(.+)?', 'Compare', { crumb: 'Compare revisions', crumbPath: '/-/compare' }),
      P('-/network/:ref(.*)?', 'Network', { crumb: 'Repository graph' }),
      P('-/graphs/:ref(.*)?', 'Contributors', { crumb: 'Contributors' }),
      P('-/branches', 'Branches', { crumb: 'Branches' }),
      P('-/tags', 'Tags', { crumb: 'Tags' }),
      P('-/issues', 'Issues', { feature: 'issues', crumb: 'Issues' }),
      P('-/issues/new', 'IssueNew', sub('Issues', '/-/issues', () => 'New', { feature: 'issues', participate: true })),
      P('-/issues/:iid(\\d+)', 'Issue', sub('Issues', '/-/issues', (r) => `#${r.params.iid}`, { feature: 'issues' })),
      P('-/boards/:board_id(\\d+)?', 'Board', { feature: 'issues', crumb: 'Issue boards', crumbPath: '/-/boards' }),
      P('-/labels', 'Labels', { crumb: 'Labels' }),
      P('-/milestones', 'Milestones', { crumb: 'Milestones' }),
      P('-/milestones/:iid(\\d+)', 'Milestone', sub('Milestones', '/-/milestones', () => 'Milestone')),
      P('-/merge_requests', 'MergeRequests', { feature: 'mrs', crumb: 'Merge requests' }),
      P('-/merge_requests/new', 'MergeRequestNew', sub('Merge requests', '/-/merge_requests', () => 'New', { feature: 'mrs', access: 30 })),
      P('-/merge_requests/:iid(\\d+)/:tab(commits|diffs|pipelines)?', 'MergeRequest', sub('Merge requests', '/-/merge_requests', (r) => `!${r.params.iid}`, { feature: 'mrs' })),
      P('-/merge_requests/:iid(\\d+)/conflicts', 'MergeRequestConflicts', sub('Merge requests', '/-/merge_requests', (r) => `!${r.params.iid} conflicts`, { feature: 'mrs' })),
      P('-/pipelines', 'Pipelines', { crumb: 'Pipelines' }),
      P('-/pipelines/new', 'PipelineNew', sub('Pipelines', '/-/pipelines', () => 'Run pipeline', { access: 30 })),
      P('-/pipelines/:id(\\d+)/:tab(test_report)?', 'Pipeline', sub('Pipelines', '/-/pipelines', (r) => `#${r.params.id}`)),
      P('-/pipeline_schedules', 'PipelineSchedules', { crumb: 'Pipeline schedules', access: 30 }),
      P('-/pipeline_schedules/new', 'PipelineScheduleForm', sub('Pipeline schedules', '/-/pipeline_schedules', () => 'New schedule', { access: 30 })),
      P('-/pipeline_schedules/:sid(\\d+)/edit', 'PipelineScheduleForm', sub('Pipeline schedules', '/-/pipeline_schedules', () => 'Edit schedule', { access: 30 })),
      P('-/jobs', 'Jobs', { crumb: 'Jobs' }),
      P('-/jobs/:id(\\d+)', 'Job', sub('Jobs', '/-/jobs', (r) => `#${r.params.id}`)),
      P('-/jobs/:id(\\d+)/artifacts/browse/:path(.*)?', 'JobArtifacts', sub('Jobs', '/-/jobs', (r) => `#${r.params.id} artifacts`)),
      P('-/environments', 'Environments', { crumb: 'Environments' }),
      P('-/environments/:eid(\\d+)', 'Environment', sub('Environments', '/-/environments', () => 'Details')),
      P('-/releases', 'Releases', { crumb: 'Releases' }),
      P('-/releases/new', 'ReleaseForm', sub('Releases', '/-/releases', () => 'New release', { access: 30 })),
      P('-/releases/:tag(.+)/edit', 'ReleaseForm', sub('Releases', '/-/releases', (r) => `Edit ${r.params.tag}`, { access: 30 })),
      P('-/packages', 'Packages', { feature: 'packages', crumb: 'Package registry' }),
      P('-/packages/:package_id(\\d+)', 'Package', sub('Package registry', '/-/packages', () => 'Package', { feature: 'packages' })),
      P('-/container_registry', 'ContainerRegistry', { feature: 'registry', crumb: 'Container registry' }),
      P('-/container_registry/:repository_id(\\d+)', 'ContainerRepository', sub('Container registry', '/-/container_registry', () => 'Image repository', { feature: 'registry' })),
      { path: '-/wikis', redirect: (to) => `${to.path.replace(/\/$/, '')}/home` },
      P('-/wikis/-/pages', 'WikiPages', wiki(() => 'All pages')),
      P('-/wikis/-/new', 'WikiEdit', wiki(() => 'New page', { access: 30 })),
      // Before the page itself: a slug may contain "/".
      P('-/wikis/:slug(.+)/edit', 'WikiEdit', wiki((r) => `Edit ${wikiTitle(r.params.slug)}`, { access: 30 })),
      P('-/wikis/:slug(.+)/history', 'WikiHistory', wiki((r) => `${wikiTitle(r.params.slug)} · History`)),
      P('-/wikis/:slug(.+)/diff', 'WikiDiff', wiki((r) => `${wikiTitle(r.params.slug)} · Changes`)),
      P('-/wikis/:slug(.+)', 'Wiki', wiki((r) => wikiTitle(r.params.slug))),
      ...snippetRoutes('-/', { access: 20 }),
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
