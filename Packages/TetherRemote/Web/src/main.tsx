// Entry point for Tether's browser client (React 19).

// The theme first, so nothing is drawn in the default theme's colours.
import './themeBoot.ts';
import { createRoot } from 'react-dom/client';
import { App } from './App.tsx';
import { measureDisplayRate } from './lib/displayRate.ts';

const root = document.getElementById('root');
if (!root) throw new Error('Tether needs a root element.');
createRoot(root).render(<App />);
measureDisplayRate();
