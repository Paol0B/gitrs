<template>
  <div class="gl-flex gl-flex-wrap gl-items-center gl-gap-2">
    <template v-for="g in groups">
      <gl-button
        v-if="canAward"
        :key="g.name"
        size="small"
        :selected="Boolean(g.mine)"
        :disabled="busy"
        :title="who(g)"
        :aria-label="`${g.name}: ${who(g)}`"
        @click="toggle(g.name)"
      >
        {{ glyph(g.name) }} {{ g.count }}
      </gl-button>
      <span
        v-else
        :key="g.name"
        class="gl-inline-flex gl-items-center gl-gap-1 gl-rounded-base gl-border-1 gl-border-solid gl-border-default gl-px-2 gl-py-1 gl-text-sm"
        :title="who(g)"
      >
        {{ glyph(g.name) }} {{ g.count }}
      </span>
    </template>
    <gl-collapsible-listbox
      v-if="canAward"
      :items="items"
      :selected="null"
      :searching="loading"
      icon="slight-smile"
      toggle-text="Add reaction"
      text-sr-only
      no-caret
      category="tertiary"
      size="small"
      header-text="Add reaction"
      no-results-text="No matching emoji"
      searchable
      @shown="load"
      @search="term = $event"
      @select="toggle"
    >
      <template #list-item="{ item }">
        <span class="gl-flex gl-items-center gl-gap-2"><span>{{ item.emoji }}</span>{{ item.text }}</span>
      </template>
    </gl-collapsible-listbox>
    <span v-if="error" class="gl-text-sm gl-text-danger">{{ error }}</span>
  </div>
</template>

<script>
import { GlButton, GlCollapsibleListbox } from '@gitlab/ui';
import { api } from '../api';
import { searchEmojis } from '../editor';
import { emojis } from '../emojis';
import { FREQUENT_EMOJIS, groupAwards } from '../issuable';
import { session } from '../session';

// Reactions of an issue, MR or comment. `path` is its …/award_emoji URL; a click adds or removes the
// current user's reaction and emits "change" with the new award list.
export default {
  name: 'AwardsBar',
  components: { GlButton, GlCollapsibleListbox },
  props: {
    awards: { type: Array, default: () => [] },
    path: { type: String, required: true },
    canAward: { type: Boolean, default: false },
  },
  data: () => ({ list: null, loading: false, term: '', busy: false, error: '' }),
  computed: {
    groups() {
      return groupAwards(this.awards, session.user && session.user.id);
    },
    items() {
      const found = this.term && this.list ? searchEmojis(this.list, this.term, 30) : FREQUENT_EMOJIS;
      return found.map((e) => ({ value: e.name, text: `:${e.name}:`, emoji: e.emoji }));
    },
  },
  watch: {
    awards: {
      immediate: true,
      // Glyphs beyond the frequent ones need the full list.
      handler(a) {
        if (a.some((x) => !FREQUENT_EMOJIS.some((f) => f.name === x.name))) this.load();
      },
    },
  },
  methods: {
    async load() {
      if (this.list || this.loading) return;
      this.loading = true;
      try {
        this.list = await emojis();
      } catch (e) {
        this.error = `Could not load emoji: ${e.message}`;
      } finally {
        this.loading = false;
      }
    },
    glyph(name) {
      const f = FREQUENT_EMOJIS.find((e) => e.name === name);
      if (f) return f.emoji;
      const e = this.list && this.list.find((x) => x.name === name || (x.aliases || []).includes(name));
      return e ? e.emoji : `:${name}:`;
    },
    who(g) {
      return g.users.join(', ');
    },
    async toggle(name) {
      if (this.busy) return;
      const mine = this.groups.find((g) => g.name === name)?.mine;
      this.busy = true;
      this.error = '';
      try {
        if (mine) {
          await api.del(`${this.path}/${mine}`);
          this.$emit('change', this.awards.filter((a) => a.id !== mine));
        } else {
          const award = await api.post(this.path, { name });
          this.$emit('change', [...this.awards, award]);
        }
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>
