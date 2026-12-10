<template>
  <div>
    <div class="gl-mb-4 gl-flex gl-flex-wrap gl-items-center gl-gap-3">
      <path-breadcrumb v-if="ref" :project="project" :ref-name="ref" :path="path" class="gl-grow" />
      <gl-button v-if="ref" :to="blobUrl">View file</gl-button>
    </div>
    <gl-alert v-if="error" variant="danger" :dismissible="false">{{ error }}</gl-alert>
    <gl-loading-icon v-else-if="!ranges" size="md" class="gl-my-5" />
    <div v-else class="app-card gl-overflow-x-auto">
      <table class="diff-table hljs">
        <tbody>
          <template v-for="(range, i) in ranges">
            <tr v-for="(line, j) in range.lines" :key="`${i}-${j}`" :class="{ 'blame-start': j === 0 && i > 0 }">
              <td v-if="j === 0" :rowspan="range.lines.length" class="blame-commit gl-px-3 gl-py-1 gl-align-top">
                <router-link :to="commitUrl(range.commit)" class="gl-block gl-truncate gl-font-bold gl-text-default" :title="range.commit.message">
                  {{ firstLine(range.commit.message) }}
                </router-link>
                <span class="gl-text-sm gl-text-subtle"><commit-author :commit="range.commit" /> · <time-ago :date="range.commit.authored_date" /></span>
              </td>
              <td class="diff-num"><span>{{ range.start + j }}</span></td>
              <td class="diff-code"><template v-if="hl && hl[range.start + j - 1]"><span v-for="(seg, k) in hl[range.start + j - 1]" :key="k" :class="seg.c">{{ seg.t }}</span></template><template v-else>{{ line }}</template></td>
            </tr>
          </template>
        </tbody>
      </table>
    </div>
  </div>
</template>

<script>
import { GlAlert, GlButton, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import CommitAuthor from '../../components/CommitAuthor.vue';
import PathBreadcrumb from '../../components/PathBreadcrumb.vue';
import TimeAgo from '../../components/TimeAgo.vue';
import { highlightLines } from '../../highlight';
import { splitRefPath } from '../../refs';
import { fileApi, projectUrl, refUrl } from '../../utils';

export default {
  name: 'ProjectBlame',
  components: { CommitAuthor, GlAlert, GlButton, GlLoadingIcon, PathBreadcrumb, TimeAgo },
  props: { project: { type: Object, required: true } },
  data: () => ({ ref: '', path: '', ranges: null, hl: null, error: '' }),
  computed: {
    blobUrl() {
      return refUrl(this.project, 'blob', this.ref, this.path);
    },
  },
  watch: {
    '$route.params.refpath': { handler: 'load', immediate: true },
  },
  methods: {
    firstLine: (m) => (m || '').split('\n')[0],
    commitUrl(c) {
      return projectUrl(this.project, `/-/commit/${c.id}`);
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
        this.ranges = Object.freeze(
          data.map((r) => {
            const out = { ...r, start };
            start += r.lines.length;
            return out;
          }),
        );
      } catch (e) {
        this.error = e.status === 404 ? 'File not found.' : e.message;
      }
    },
  },
};
</script>
