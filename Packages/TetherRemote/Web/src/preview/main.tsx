import { createRoot } from 'react-dom/client';
import { CSPProvider } from '@base-ui/react/csp-provider';
import { readSource } from './useSimulators.ts';

const root = createRoot(document.getElementById('root')!);

readSource().then(async source => {
  document.title = source.name + ' · Tether Preview';
  const { EditNotice } = await import('./EditNotice.tsx');
  if (source.screenToken) {
    // Install the in-memory host before App or its theme reads browser preferences.
    const { prepare, rememberReview, select } = await import('./live.ts');
    prepare(source);
    await import('../themeBoot.ts');
    const [{ App }] = await Promise.all([
      import('../App.tsx'),
      source.agent && import('./agent.ts').then(agent => agent.prepareAgent()),
    ]);
    const { followDisplayRate } = await import('../lib/displayRate.ts');
    const { picturesInPage } = await import('./screen.ts');
    // In Live mode the server loads the edits into the app.
    if (source.follows && picturesInPage()) (await import('./followEdits.ts')).followEdits(() => {});
    root.render(
      <CSPProvider disableStyleElements>
        <App onFrozenReview={rememberReview} onSelection={select} />
        <EditNotice />
      </CSPProvider>,
    );
    followDisplayRate();
  } else {
    await import('../themeBoot.ts');
    const { Workspace } = await import('./direct.tsx');
    root.render(<CSPProvider disableStyleElements><Workspace source={source} /><EditNotice /></CSPProvider>);
  }
}).catch(() => root.render(<p role="alert" className="p-4">Could not load this preview. Check the Tether server and refresh.</p>));
