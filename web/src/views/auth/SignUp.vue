<template>
  <auth-layout title="Create your gitrs account">
    <gl-alert v-if="!session.registrationOpen" variant="info" :dismissible="false">
      Registration is disabled on this instance. Ask an administrator for an invitation link.
    </gl-alert>
    <template v-else>
      <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
      <gl-form @submit.prevent="submit">
        <gl-form-group label="Full name" label-for="name">
          <gl-form-input id="name" v-model="name" autocomplete="name" required autofocus />
        </gl-form-group>
        <gl-form-group label="Username" label-for="username" description="Your projects live under this name.">
          <gl-form-input id="username" v-model="username" autocomplete="username" required />
        </gl-form-group>
        <p class="auth-note gl-mb-4">Next you choose a password. It never leaves your browser.</p>
        <gl-button type="submit" variant="confirm" block :loading="busy" :disabled="!name.trim() || !username.trim()">Continue</gl-button>
      </gl-form>
    </template>
    <template #after>
      Already have an account? <router-link to="/users/sign_in">Sign in</router-link>
    </template>
  </auth-layout>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput } from '@gitlab/ui';
import { api } from '../../api';
import AuthLayout from '../../components/AuthLayout.vue';
import { session } from '../../session';

export default {
  name: 'SignUp',
  components: { AuthLayout, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput },
  data: () => ({ session, name: '', username: '', busy: false, error: '' }),
  created() {
    document.title = 'Register · gitrs';
  },
  methods: {
    async submit() {
      this.busy = true;
      this.error = '';
      try {
        const { enroll_token: token } = await api.post('/-/auth/signup', { username: this.username.trim(), name: this.name.trim() });
        this.$router.push(`/users/enroll/${encodeURIComponent(token)}`).catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>
