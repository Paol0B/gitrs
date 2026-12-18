<template>
  <div class="file-page">
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <ref-selector v-if="ref" :value="ref" :project="project" @input="switchRef" />
      <path-breadcrumb v-if="ref" :project="project" :ref-name="ref" :path="path" class="gl-grow" />
    </div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="!ranges" size="md" class="gl-my-5" />
    <div v-else class="app-card file-card">
      <file-header :name="path.split('/').pop()" :items="actions">
        <span class="gl-text-sm gl-text-subtle">{{ summary }}</span>
        <div class="gl-grow"></div>
        <gl-button size="small" :to="url('blob')">View file</gl-button>
      </file-header>
      <div ref="body" class="blame-view file-body hljs" tabindex="0">
        <table class="diff-table">
          <tbody>
            <template v-for="(range, i) in ranges">
              <tr v-for="(line, j) in range.lines" :key="`${i}-${j}`" :class="{ 'blame-start': j === 0 && i > 0, hl: $route.hash === `#L${range.start + j}` }">
                <td v-if="j === 0" :rowspan="range.lines.length" class="blame-commit" :style="{ '--blame-age': range.age }">
                  <div class="blame-info">
                    <router-link :to="commitUrl(range.commit)" class="gl-block gl-truncate gl-font-bold gl-text-default" :title="range.commit.message">
                      {{ firstLine(range.commit.message) }}
                    </router-link>
                    <div class="gl-flex gl-items-center gl-gap-2 gl-text-sm gl-text-subtle">
                      <span class="gl-min-w-0 gl-truncate"><commit-author :commit="range.commit" /> · <time-ago :date="range.commit.authored_date" /></span>
                      <span class="gl-grow"></span>
                      <router-link :to="commitUrl(range.commit)" class="gl-font-monospace">{{ range.commit.id.slice(0, 8) }}</router-link>
                      <router-link v-if="range.prior" :to="range.prior" class="gl-text-subtle" title="View blame prior to this change" aria-label="View blame prior to this change">
                        <gl-icon name="doc-versions" :size="14" />
                      </router-link>
                    </div>
                  </div>
                </td>
                <td class="diff-num"><a :id="`L${range.start + j}`" :href="`#L${range.start + j}`" @click.prevent="selectLine(range.start + j)">{{ range.start + j }}</a></td>
                <td class="diff-code"><template v-if="hl && hl[range.start + j - 1]"><span v-for="(seg, k) in hl[range.start + j - 1]" :key="k" :class="seg.c">{{ seg.t }}</span></template><template v-else>{{ line }}</template></td>
              </tr>
            </template>
          </tbody>
        </table>
      </div>
    </div>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlIcon, GlLoadingIcon } from '@gitlab/ui';
import { api, apiUrl } from '../../api';
import { blameAges } from '../../code';
import CommitAuthor from '../../components/CommitAuthor.vue';
import FileHeader from '../../components/FileHeader.vue';
import PathBreadcrumb from '../../components/PathBreadcrumb.vue';
import RefSelector from '../../components/RefSelector.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { highlightLines } from '../../highlight';
import { splitRefPath } from '../../refs';
import { fileApi, projectUrl, refUrl } from '../../utils';

export default {
  name: 'ProjectBlame',
  components: { CommitAuthor, FileHeader, GlAlert, GlButton, GlIcon, GlLoadingIcon, PathBreadcrumb, RefSelector, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ ref: '', path: '', ranges: null, hl: null, error: '' }),
  computed: {
    summary() {
      const lines = this.ranges.reduce((n, r) => n + r.lines.length, 0);
      const commits = new Set(this.ranges.map((r) => r.commit.id)).size;
      return `${lines} ${lines === 1 ? 'line' : 'lines'} · ${commits} ${commits === 1 ? 'commit' : 'commits'}`;
    },
    actions() {
      const raw = apiUrl(fileApi(this.project, this.path, '/raw'), { ref: this.ref });
      return [
        { items: [{ text: 'History', icon: 'history', to: this.url('commits') }] },
        { bordered: true, items: [
          { text: 'Open raw', icon: 'doc-code', href: raw, extraAttrs: { target: '_blank', rel: 'noopener' } },
          { text: 'Download', icon: 'download', href: raw, extraAttrs: { download: this.path.split('/').pop() } },
        ] },
      ];
    },
  },
  watch: {
    '$route.params.refpath': { handler: 'load', immediate: true },
  },
  methods: {
    firstLine: (m) => (m || '').split('\n')[0],
    url(kind) {
      return refUrl(this.project, kind, this.ref, this.path);
    },
    commitUrl(c) {
      return projectUrl(this.project, `/-/commit/${c.id}`);
    },
    switchRef(ref) {
      this.$router.push(refUrl(this.project, 'blame', ref, this.path)).catch(() => {});
    },
    selectLine(n) {
      this.$router.replace({ hash: `#L${n}` }).catch(() => {});
    },
    async load() {
      this.ranges = null;
      this.error = '';
      const refpath = this.$route.params.refpath;
      try {
        const { ref, path } = await splitRefPath(this.project, refpath);
        this.ref = ref;
        this.path = path;
        const data = await api.get(fileApi(this.project, path, '/blame'), { ref });
        if (refpath !== this.$route.params.refpath) return; // a newer navigation won
        let start = 1;
        this.hl = null;
        highlightLines(data.flatMap((r) => r.lines).join('\n'), path).then((hl) => {
          if (refpath === this.$route.params.refpath) this.hl = hl && Object.freeze(hl);
        });
        const ages = blameAges(data.map((r) => r.commit.authored_date));
        this.ranges = Object.freeze(
          data.map((r, i) => {
            // git names the commit before this one with the path the file had then.
            const [sha, ...old] = (r.commit.parent_ids[0] || '').split(' ');
            const out = { ...r, start, age: `${ages[i]}%`, prior: sha ? refUrl(this.project, 'blame', sha, old.join(' ') || path) : null };
            start += r.lines.length;
            return out;
          }),
        );
        this.$nextTick(() => {
          this.$refs.body?.focus({ preventScroll: true });
          if (this.$route.hash) document.getElementById(this.$route.hash.slice(1))?.scrollIntoView({ block: 'center' });
        });
      } catch (e) {
        this.error = e.status === 404 ? 'File not found.' : e.message;
      }
    },
  },
};
</script>
