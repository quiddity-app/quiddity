'use client';

import { useEffect, useId, type ReactNode } from 'react';
import { createPortal } from 'react-dom';

import { useBack } from './use-back';

/**
 * A dialog over the whole window, which Escape, the back gesture and a click
 * outside close. It is drawn in the body: the left pane is transformed, which
 * would make `fixed` mean that pane rather than the window. It is above the
 * screen that stands in for a graph not yet joined, which can open one.
 */
export function Modal({
  title,
  onCancel,
  children,
}: Readonly<{ title: string; onCancel: () => void; children: ReactNode }>) {
  const heading = useId();
  useBack(true, onCancel);
  // The dialog is modal, so Escape is heard wherever the focus is in it.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        onCancel();
      }
    };
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('keydown', onKey);
    };
  }, [onCancel]);

  return createPortal(
    <div className="fixed inset-0 z-60 flex items-start justify-center p-4 pt-[12vh] font-normal">
      <button
        type="button"
        tabIndex={-1}
        aria-label="Cancel"
        className="absolute inset-0 bg-scrim"
        onClick={onCancel}
      />
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={heading}
        className="relative max-h-[75vh] w-full max-w-md overflow-y-auto rounded-lg border border-border bg-surface p-4 text-base text-ink shadow-overlay"
      >
        <h2 id={heading} className="mb-2 font-semibold break-words">
          {title}
        </h2>
        {children}
      </div>
    </div>,
    document.body,
  );
}
