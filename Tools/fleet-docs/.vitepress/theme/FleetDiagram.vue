<script setup>
import { nextTick, ref } from 'vue'

defineProps({ label: String, src: String })

const dialog = ref()
const viewport = ref()
const zoom = ref(1)
const aspect = ref(1)

function show(event) {
  const image = event.currentTarget.querySelector('img')
  aspect.value = image.naturalWidth / image.naturalHeight || 1
  dialog.value.showModal()
  setZoom(1)
}

// Keep the same point in the middle while the scrollable image changes size.
async function setZoom(value) {
  const box = viewport.value
  const x = (box.scrollLeft + box.clientWidth / 2) / box.scrollWidth
  const y = (box.scrollTop + box.clientHeight / 2) / box.scrollHeight
  zoom.value = value
  await nextTick()
  box.scrollLeft = x * box.scrollWidth - box.clientWidth / 2
  box.scrollTop = y * box.scrollHeight - box.clientHeight / 2
}
</script>

<template>
  <button class="preview" type="button" aria-haspopup="dialog" :aria-label="'Show full diagram: ' + label" @click="show">
    <img :src="src" :alt="label" loading="lazy">
    <span>
      <svg width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true">
        <path d="M2 6V2h4m4 0h4v4m0 4v4h-4m-4 0H2v-4"/>
      </svg>
      Show full
    </span>
  </button>
  <dialog class="fleet-viewer" ref="dialog" :aria-label="label">
    <header>
      <strong>{{ label }}</strong>
      <button type="button" aria-label="Zoom out" :disabled="zoom <= 1" @click="setZoom(zoom - 0.5)">−</button>
      <button type="button" aria-label="Fit diagram to window" @click="setZoom(1)">Fit</button>
      <button type="button" aria-label="Zoom in" :disabled="zoom >= 6" @click="setZoom(zoom + 0.5)">+</button>
      <button type="button" autofocus @click="dialog.close()">Close</button>
    </header>
    <div ref="viewport" class="viewport" tabindex="0" :aria-label="label" role="region">
      <img :src="src" :alt="label" loading="lazy" :style="{ '--zoom': zoom, '--aspect': aspect }">
    </div>
  </dialog>
</template>

<style scoped>
.preview {
  display: block;
  width: 100%;
  background: white;
  border-radius: 8px;
  cursor: zoom-in;
  padding: 8px;
}
.preview img {
  margin: auto;
  max-width: 100%;
  height: auto;
}
.preview span, header button {
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 6px;
  font-size: 14px;
  font-weight: 600;
  line-height: 1;
  border-radius: 6px;
  padding: 0 12px;
}
.preview span {
  margin-left: auto;
  width: fit-content;
  height: 34px;
  color: #303038;
  background: #eeeef1;
}
.preview:hover span { background: #dfdfe6; }
:global(html:has(dialog.fleet-viewer[open])) { overflow: hidden; }
dialog {
  position: fixed;
  inset: 0;
  margin: 0;
  border: 0;
  padding: 0;
  width: 100%;
  height: 100%;
  max-width: none;
  max-height: none;
  background: white;
  color: var(--vp-c-text-1);
}
dialog[open] { display: flex; flex-direction: column; }
header {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: 6px;
  padding: 8px 12px;
  background: var(--vp-c-bg-soft);
}
strong {
  margin-right: auto;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
header button {
  min-width: 42px;
  min-height: 42px;
  background: var(--vp-c-bg);
}
header button:hover { background: var(--vp-c-default-3); }
header button:disabled { opacity: .45; }
.viewport {
  flex: 1;
  display: flex;
  container-type: size;
  overflow: auto;
  overscroll-behavior: contain;
}
.viewport img {
  flex: none;
  margin: auto;
  max-width: none;
  width: calc(min(100cqw, 100cqh * var(--aspect)) * var(--zoom));
  height: auto;
}
button:focus-visible, .viewport:focus-visible {
  outline: 2px solid var(--vp-c-brand-1);
  outline-offset: -2px;
}
</style>
