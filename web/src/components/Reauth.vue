<template>
  <gl-modal
    v-model="visible"
    modal-id="reauth"
    size="sm"
    title="Confirm it's you"
    :action-primary="primary"
    :action-cancel="{ text: 'Cancel' }"
    @primary.prevent="submit"
    @hidden="$emit('done', ok)"
  >
    <p>This change needs a recent proof that it is you.</p>
    <gl-loading-icon v-if="!sec && !error" size="md" />
    <gl-form v-if="sec" @submit.prevent="submit">
      <template v-if="sec.has_password">
        <input type="text" name="username" autocomplete="username" :value="session.user.username" class="gl-hidden" readonly aria-hidden="true" tabindex="-1" />
        <gl-form-group label="Password" label-for="reauth-pw">
          <gl-form-input id="reauth-pw" v-model="password" type="password" autocomplete="current-password" autofocus />
        </gl-form-group>
      </template>
      <gl-form-group v-if="sec.totp_enabled" :label="sec.has_password ? 'Or an authentication code' : 'Authentication code'" label-for="reauth-code">
        <gl-form-input id="reauth-code" v-model="code" autocomplete="one-time-code" inputmode="text" class="gl-font-monospace" />
      </gl-form-group>
      <gl-button v-if="passkey" block icon="passkey" :disabled="busy" @click="usePasskey">Use a passkey</gl-button>
      <template v-if="!canProve">
        <p>Sign in again to continue, then repeat the change.</p>
        <gl-button v-for="i in providers" :key="i" block @click="signIn(i)">Sign in with {{ label(i) }}</gl-button>
      </template>
      <!-- Lets Enter submit the form. -->
      <button type="submit" class="gl-sr-only" tabindex="-1">Confirm</button>
    </gl-form>
    <p v-if="error" class="gl-mb-0 gl-mt-3 gl-text-danger" role="alert">{{ error }}</p>
  </gl-modal>
</template>

<script>
import { GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal } from '@gitlab/ui';
import { api } from '../api';
import { LoginError, opaqueReauth, preloadOpaque } from '../opaque';
import { session } from '../session';
import { credentialToJSON, requestOptions, webauthnSupported } from '../webauthn';

// The dialog of reauth.js. Emits "done" with true when the server accepted a proof.
export default {
  name: 'ReauthDialog',
  components: { GlButton, GlForm, GlFormGroup, GlFormInput, GlLoadingIcon, GlModal },
  data: () => ({ session, visible: true, sec: null, password: '', code: '', busy: false, ok: false, error: '' }),
  computed: {
    passkey() {
      return webauthnSupported() && this.sec.passkeys.length > 0;
    },
    canProve() {
      return this.sec.has_password || this.sec.totp_enabled || this.passkey;
    },
    providers() {
      return [...new Set(this.sec.oidc_identities.map((i) => i.provider))];
    },
    primary() {
      const attributes = { variant: 'confirm', loading: this.busy, disabled: !this.password && !this.code.trim() };
      return this.sec && (this.sec.has_password || this.sec.totp_enabled) ? { text: 'Confirm', attributes } : undefined;
    },
  },
  async created() {
    preloadOpaque();
    try {
      this.sec = await api.get('/-/profile/security');
    } catch (e) {
      this.error = e.message;
    }
  },
  methods: {
    label(name) {
      return session.oidcProviders.find((p) => p.name === name)?.label || name;
    },
    async prove(fn, wrong) {
      this.busy = true;
      this.error = '';
      try {
        await fn();
        this.ok = true;
        this.visible = false;
      } catch (e) {
        if (e instanceof LoginError || e.status === 401) this.error = wrong;
        else if (e.status === 429) this.error = 'Too many attempts. Wait a moment and try again.';
        else if (e.name === 'NotAllowedError') this.error = 'The passkey request was cancelled or timed out.';
        else this.error = e.message;
      } finally {
        this.busy = false;
      }
    },
    submit() {
      if (this.busy) return undefined;
      if (this.password) return this.prove(() => opaqueReauth(session.user.username, this.password), 'Wrong password.');
      const code = this.code.trim();
      return code ? this.prove(() => api.post('/-/profile/reauth', { code }), 'Wrong code.') : undefined;
    },
    usePasskey() {
      return this.prove(async () => {
        const start = await api.post('/-/profile/reauth/webauthn/start');
        const cred = await navigator.credentials.get({ publicKey: requestOptions(start.publicKey) });
        await api.post('/-/profile/reauth', { credential: credentialToJSON(cred) });
      }, 'The passkey was not accepted.');
    },
    signIn(provider) {
      const back = encodeURIComponent(window.location.pathname);
      window.location.assign(`/-/auth/oidc/${encodeURIComponent(provider)}/start?redirect=${back}`);
    },
  },
};
</script>
