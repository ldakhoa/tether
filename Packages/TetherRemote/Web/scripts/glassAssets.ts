// @moerat/liquid-glass 0.1.0 ships a Blob worker and injects a <style>.
// The paired page only loads same-origin files. Extract those two resources in
// Vite instead of changing the host's content security policy. A different
// package layout must fail the build so an upgrade can't silently break glass.
import type { Plugin } from 'vite';

const stylesheet = 'virtual:remote-glass.css';

export function glassAssets(): Plugin {
  let css = '';
  let worker: string | undefined;
  let patchedScroll = false;
  return {
    name: 'tether-glass-assets',
    apply: 'build',
    enforce: 'pre',
    resolveId(id) {
      if (id === stylesheet) return '\0' + stylesheet;
    },
    load(id) {
      if (id === '\0' + stylesheet) return css;
    },
    transform(code, id) {
      if (!id.includes('/@moerat/liquid-glass/dist/chunks/')) return;
      if (/\/scene-.*\.js$/.test(id)) {
        // In WebKit the library's own 120 Hz pacer scrolls a hidden element.
        // Treating those events as page changes prevents it from ever resting.
        // Keep native scrolling and the pacer itself intact.
        const scroll = /window\.addEventListener\("scroll", (\w+), (\w+)\);/;
        if (!scroll.test(code)) this.error('Unexpected Liquid Glass scroll handler.');
        patchedScroll = true;
        return code.replace(scroll,
          'window.addEventListener("scroll", event => { if (!event.target?.classList?.contains("lg-boost-pacer")) $1(); }, $2);');
      }
      if (/\/client-.*\.js$/.test(id)) {
        const inline = /^var \w+ = (".+"), \w+ = typeof self .*\nfunction (\w+)\([\s\S]*?\n}\n(?=\/\/ src\/render\/client\.ts)/m.exec(code);
        if (!inline) this.error('Unexpected Liquid Glass worker. Check the installed version.');
        worker = this.emitFile({ type: 'asset', name: 'glass-worker.js', source: JSON.parse(inline[1]) });
        return code.replace(inline[0], () =>
          `function ${inline[2]}(options) { return new Worker(import.meta.ROLLUP_FILE_URL_${worker}, { ...options, type: 'module' }); }\n`);
      }
      if (/\/styles-.*\.js$/.test(id)) {
        // Resolve only the package's literal class names and duration. Never
        // evaluate third-party JavaScript to generate a style sheet.
        const styles = /^var (.+?), \w+ = `([\s\S]*?)`, \w+ = .*\nfunction (\w+)\([^]*?\n}\n/m.exec(code);
        if (!styles || !styles[0].includes('data-lg-styles')) this.error('Unexpected Liquid Glass stylesheet.');
        const names = new Map(Array.from(styles[1].matchAll(/(\w+) = "([\w-]+)"|(\w+) = (\.\d+)/g),
          ([, name, text, key, number]) => [name ?? key, text ?? number] as const));
        css = styles[2].replace(/\$\{(\w+)\}/g, (_, key) => {
          const value = names.get(key);
          if (!value) this.error('Unknown Liquid Glass style token.');
          return value;
        });
        return code.replace(styles[0], () => `import '${stylesheet}';\nvar ${styles[1]};\nfunction ${styles[3]}() {}\n`);
      }
    },
    generateBundle() {
      if (!worker || !patchedScroll || !css.includes('lg-boost-pacer') || css.includes('${')) {
        this.error('Check the Liquid Glass package layout before building the browser client.');
      }
    },
  };
}
