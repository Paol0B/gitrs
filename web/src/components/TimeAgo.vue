<template>
  <time :datetime="date" :title="full">{{ ago }}</time>
</template>

<script>
import { formatDate, timeAgo } from '../utils';

export default {
  name: 'TimeAgo',
  props: { date: { type: String, default: null } },
  computed: {
    ago() {
      return timeAgo(this.date);
    },
    full() {
      return formatDate(this.date);
    },
  },
};
</script>
