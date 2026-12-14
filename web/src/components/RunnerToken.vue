<template>
  <gl-alert variant="success" :title="title" class="gl-mb-4" @dismiss="$emit('dismiss')">
    <p>Register it on the machine where gitlab-runner is installed. The token is shown only now.</p>
    <gl-form-input-group :value="command" readonly select-on-click class="gl-font-monospace">
      <template #append><gl-clipboard-button :text="command" title="Copy command" /></template>
    </gl-form-input-group>
    <p class="gl-mb-0 gl-mt-3">Token: <code class="gl-break-all">{{ token }}</code> <gl-clipboard-button :text="token" title="Copy token" size="small" category="tertiary" /></p>
  </gl-alert>
</template>

<script>
import { GlAlert, GlClipboardButton, GlFormInputGroup } from '@gitlab/ui';
import { session } from '../session';

// The token of a runner just created (or reset), with its `gitlab-runner register` command. Emits "dismiss".
export default {
  name: 'RunnerToken',
  components: { GlAlert, GlClipboardButton, GlFormInputGroup },
  props: { token: { type: String, required: true }, title: { type: String, default: 'Runner created' } },
  computed: {
    command() {
      return `gitlab-runner register --url ${session.externalUrl} --token ${this.token}`;
    },
  },
};
</script>
