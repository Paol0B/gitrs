<template>
  <div class="job-log" role="log">
    <div v-if="truncated" class="log-line gl-text-subtle">
      <span class="log-num"></span>Showing the last {{ maxLines }} lines. Open the raw log for the complete output.
    </div>
    <div
      v-for="line in visible"
      :key="line.n"
      class="log-line"
      :class="{ 'log-header': line.header !== null }"
      @click="line.header !== null && toggle(line.header)"
    >
      <span class="log-num">{{ line.n }}</span>
      <span v-if="line.header !== null" class="gl-mr-1">{{ collapsed[line.header] ? '▸' : '▾' }}</span>
      <span><span v-for="(s, i) in line.segs" :key="i" :class="s.c">{{ s.t }}</span></span>
      <span v-if="line.header !== null && duration(line.header)" class="log-duration">{{ duration(line.header) }}</span>
    </div>
    <div v-if="!lines.length" class="log-line gl-text-subtle"><span class="log-num"></span>{{ placeholder }}</div>
  </div>
</template>

<script>
import { capSegments, parseLog } from '../joblog';
import { formatDuration } from '../utils';

const MAX_LINES = 10000;

// Renders a job trace with ANSI colors and collapsible sections (text nodes only, no v-html).
export default {
  name: 'JobLog',
  props: {
    text: { type: String, default: '' },
    placeholder: { type: String, default: 'No log output yet.' },
  },
  data: () => ({ lines: [], sections: [], collapsed: {}, truncated: false, maxLines: MAX_LINES }),
  computed: {
    visible() {
      return this.lines.filter((l) => !this.hidden(l.owner));
    },
  },
  watch: {
    text: {
      immediate: true,
      handler(t) {
        const { lines, sections } = parseLog(t || '');
        this.truncated = lines.length > MAX_LINES;
        this.lines = Object.freeze(capSegments(this.truncated ? lines.slice(-MAX_LINES) : lines));
        this.sections = Object.freeze(sections);
        const collapsed = {};
        sections.forEach((s) => {
          collapsed[s.id] = s.id in this.collapsed ? this.collapsed[s.id] : s.collapsed;
        });
        this.collapsed = collapsed;
      },
    },
  },
  methods: {
    hidden(id) {
      for (let s = id; s !== null && s !== undefined; s = this.sections[s].parent) {
        if (this.collapsed[s]) return true;
      }
      return false;
    },
    toggle(id) {
      this.collapsed = { ...this.collapsed, [id]: !this.collapsed[id] };
    },
    duration(id) {
      const s = this.sections[id];
      return s && s.end !== null ? formatDuration(s.end - s.start) : '';
    },
  },
};
</script>
