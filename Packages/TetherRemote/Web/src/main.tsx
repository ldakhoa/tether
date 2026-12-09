// Entry point for Tether's browser client (React 19).

import { createRoot } from 'react-dom/client';
import { App } from './App.tsx';

const root = document.getElementById('root');
if (!root) throw new Error('Tether needs a root element.');
createRoot(root).render(<App />);
