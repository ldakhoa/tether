// Components also render in the Node test harness, where there is no Vite environment.
export const browserPreview = import.meta.env?.MODE === 'preview';
