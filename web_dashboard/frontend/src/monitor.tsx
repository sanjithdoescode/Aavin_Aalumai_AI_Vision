import React from 'react';
import ReactDOM from 'react-dom/client';
import { KioskApp } from './kiosk/KioskApp';
import './styles/index.css';

ReactDOM.createRoot(document.getElementById('root') as HTMLElement).render(
  <React.StrictMode>
    <KioskApp />
  </React.StrictMode>
);
