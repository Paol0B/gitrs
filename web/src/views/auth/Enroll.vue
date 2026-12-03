<template>
  <auth-layout :title="title" :subtitle="info ? `${info.name} (@${info.username})` : ''">
    <gl-alert v-if="error" variant="danger" class="gl-mb-4" @dismiss="error = ''">{{ error }}</gl-alert>
    <gl-loading-icon v-if="loading" size="md" class="gl-my-5" />
    <gl-alert v-else-if="invalid" variant="warning" :dismissible="false">
      This link is invalid, expired or already used. Ask an administrator for a new one.
    </gl-alert>
    <gl-form v-else @submit.prevent="submit">
      <p class="auth-note gl-mb-4">Your password is used with the OPAQUE protocol: the server never sees it.</p>
      <input type="text" name="username" autocomplete="username" :value="info.username" class="gl-hidden" readonly aria-hidden="true" tabindex="-1" />
      <gl-form-group label="Password" label-for="pw" :description="`At least ${min} characters.`">
        <div class="password-field">
          <gl-form-input id="pw" v-model="password" :type="show ? 'text' : 'password'" autocomplete="new-password" required autofocus />
          <gl-button
            class="password-toggle"
            size="small"
            category="tertiary"
            :icon="show ? 'eye-slash' : 'eye'"
            :aria-label="show ? 'Hide password' : 'Show password'"
            :title="show ? 'Hide password' : 'Show password'"
            @click="show = !show"
          />
        </div>
      </gl-form-group>
      <gl-form-group label="Confirm password" label-for="pw2" :state="mismatch ? false : null" invalid-feedback="Passwords do not match.">
        <gl-form-input id="pw2" v-model="confirm" :type="show ? 'text' : 'password'" autocomplete="new-password" required :state="mismatch ? false : null" />
      </gl-form-group>
      <gl-button type="submit" variant="confirm" block :loading="busy" :disabled="!valid">Set password and sign in</gl-button>
      <p v-if="busy" class="gl-mb-0 gl-mt-3 gl-text-center gl-text-sm gl-text-subtle">Deriving keys, this can take a few seconds…</p>
    </gl-form>
  </auth-layout>
</template>

<script>
import { GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon } from '@gitlab/ui';
import { api } from '../../api';
import AuthLayout from '../../components/AuthLayout.vue';
import { MIN_PASSWORD, opaqueLogin, opaqueRegister, preloadOpaque } from '../../opaque';
import { loadSession, session } from '../../session';

export default {
  name: 'Enroll',
  components: { AuthLayout, GlAlert, GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon },
  data: () => ({ info: null, loading: true, invalid: false, password: '', confirm: '', busy: false, error: '', min: MIN_PASSWORD, show: false }),
  computed: {
    token() {
      return this.$route.params.token;
    },
    title() {
      const p = this.info && this.info.purpose;
      if (p === 'reset') return 'Reset your password';
      if (p === 'first_admin') return 'Set up the administrator account';
      return 'Set your password';
    },
    mismatch() {
      return Boolean(this.confirm) && this.confirm !== this.password;
    },
    valid() {
      return this.password.length >= MIN_PASSWORD && this.password === this.confirm;
    },
  },
  async created() {
    document.title = 'Set password · gitrs';
    preloadOpaque();
    try {
      this.info = await api.get(`/-/auth/enroll/${encodeURIComponent(this.token)}`);
    } catch (e) {
      if (e.status === 404) this.invalid = true;
      else this.error = e.message;
    } finally {
      this.loading = false;
    }
  },
  methods: {
    async submit() {
      this.busy = true;
      this.error = '';
      try {
        const token = this.token;
        const { username } = await opaqueRegister(
          this.password,
          (registrationRequest) => api.post('/-/auth/opaque/register/start', { token, registrationRequest }),
          (registrationRecord) => api.post('/-/auth/opaque/register/finish', { token, registrationRecord }),
        );
        // The enrollment link is consumed; any previous session cookie may be gone, refresh the CSRF token.
        await loadSession();
        await opaqueLogin(username || this.info.username, this.password);
        this.password = '';
        this.confirm = '';
        await loadSession();
        this.$router.replace(session.mfaPending ? { path: '/users/sign_in', query: { mfa: '1' } } : '/').catch(() => {});
      } catch (e) {
        this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
  },
};
</script>
