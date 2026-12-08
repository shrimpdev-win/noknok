import {begin,$} from './shared/api.js';
const frame=$('#frame');
await begin(s => {
  frame.toggleAttribute('data-paused', s.phase === 'paused');
});
