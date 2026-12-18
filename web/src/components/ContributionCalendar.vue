<template>
  <section class="gl-mb-6">
    <h2 class="gl-heading-3">{{ heading }}</h2>
    <div class="app-card cal">
      <p v-if="error" class="gl-m-0 gl-text-subtle">{{ error }}</p>
      <gl-loading-icon v-else-if="!data" size="sm" class="gl-my-6" />
      <template v-else>
        <div class="cal-scroll">
          <svg :width="LEFT + cal.weeks.length * STEP" :height="TOP + 7 * STEP" class="gl-block" role="img" :aria-label="heading" @mouseover="hover" @mouseleave="tip = null">
            <text v-for="m in cal.months" :key="m.col" :x="LEFT + m.col * STEP" y="10" class="cal-label">{{ m.label }}</text>
            <text v-for="(d, i) in ['Mon', 'Wed', 'Fri']" :key="d" x="0" :y="TOP + (i * 2 + 1) * STEP + 9" class="cal-label">{{ d }}</text>
            <g v-for="(week, w) in cal.weeks" :key="w" :transform="`translate(${LEFT + w * STEP}, ${TOP})`">
              <rect v-for="(day, d) in week" :key="day.day" :y="d * STEP" width="11" height="11" rx="2" :class="`cal-l${day.level}`" :data-tip="tipText(day)" />
            </g>
          </svg>
        </div>
        <div class="gl-mt-3 gl-flex gl-flex-wrap gl-items-center gl-gap-3 gl-text-sm gl-text-subtle">
          <span class="gl-grow">{{ breakdown }}</span>
          <span class="gl-flex gl-items-center gl-gap-1" aria-hidden="true">
            Less <span v-for="l in 5" :key="l" class="cal-box" :class="`cal-l${l - 1}`"></span> More
          </span>
        </div>
        <div v-if="tip" class="cal-tip" :style="{ left: `${tip.x}px`, top: `${tip.y}px` }">{{ tip.text }}</div>
      </template>
    </div>
  </section>
</template>

<script>
import { GlLoadingIcon } from '@gitlab/ui';
import { api } from '../api';
import { calendarWeeks } from '../identity';
import { formatDay } from '../utils';

const plural = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

// A user's contributions of the last year, one square per day (commits on default branches, issues
// and merge requests opened, among what the viewer can see).
export default {
  name: 'ContributionCalendar',
  components: { GlLoadingIcon },
  props: { userId: { type: Number, required: true } },
  data: () => ({ data: null, error: '', tip: null, LEFT: 30, TOP: 18, STEP: 14 }),
  computed: {
    cal() {
      return calendarWeeks(this.data.days, new Date());
    },
    heading() {
      return this.data ? `${plural(this.cal.total, 'contribution')} in the last year` : 'Contributions';
    },
    breakdown() {
      const d = this.data;
      const parts = [plural(d.commits, 'commit'), plural(d.issues, 'issue'), plural(d.merge_requests, 'merge request')];
      return parts.join(' · ') + (d.partial ? ' · some projects could not be read in time' : '');
    },
  },
  watch: {
    userId: { handler: 'load', immediate: true },
  },
  methods: {
    tipText: (day) => `${day.count ? plural(day.count, 'contribution') : 'No contributions'} on ${formatDay(day.date)}`,
    async load(id) {
      this.data = null;
      this.error = '';
      try {
        const data = await api.get(`/-/users/${id}/contributions`);
        if (id === this.userId) this.data = data;
      } catch (e) {
        if (id === this.userId) this.error = e.message;
      }
    },
    // One tooltip for the whole grid, above the square under the pointer.
    hover(e) {
      const text = e.target.dataset.tip;
      if (!text) {
        this.tip = null;
        return;
      }
      const [r, card] = [e.target.getBoundingClientRect(), this.$el.querySelector('.cal').getBoundingClientRect()];
      this.tip = { text, x: r.left - card.left + r.width / 2, y: r.top - card.top - 6 };
    },
  },
};
</script>
