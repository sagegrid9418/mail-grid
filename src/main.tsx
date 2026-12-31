import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { installTauriBridge } from './bridge';
import { DesktopRoot } from './DesktopRoot';
import './style.css';
import './controls.css';
import './theme.css';

installTauriBridge();

createRoot(document.getElementById('root')!).render(
  <StrictMode>
    <DesktopRoot />
  </StrictMode>,
);
