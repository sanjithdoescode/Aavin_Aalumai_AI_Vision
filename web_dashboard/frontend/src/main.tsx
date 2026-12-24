import React from 'react';
import ReactDOM from 'react-dom/client';
import { LazyMotion } from 'motion/react';
import { App } from './App';
import './styles/index.css';

const loadFeatures = () => import('./lib/motion-features').then((mod) => mod.default);

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>
    <LazyMotion strict features={loadFeatures}>
      <App />
    </LazyMotion>
  </React.StrictMode>
);
