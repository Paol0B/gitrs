import { api } from './api';

let list = null;
// The ~1900 shortcodes of GET /-/emojis, fetched once per page load.
export function emojis() {
  if (!list) {
    list = api.get('/-/emojis').then((l) => Object.freeze(l));
    list.catch(() => {
      list = null;
    });
  }
  return list;
}
