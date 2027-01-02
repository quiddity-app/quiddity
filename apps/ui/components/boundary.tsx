'use client';

import { Component, Suspense, type ReactNode } from 'react';

class ErrorBoundary extends Component<
  { fallback: (error: Error) => ReactNode; children: ReactNode },
  { error: Error | null }
> {
  state = { error: null as Error | null };
  static getDerivedStateFromError(error: Error) {
    return { error };
  }
  render() {
    return this.state.error
      ? this.props.fallback(this.state.error)
      : this.props.children;
  }
}

/**
 * Every independently loading region gets one of these, so that a slow or
 * failing region neither blocks nor takes down its neighbours.
 */
export function Region({
  pending,
  failed,
  children,
}: Readonly<{
  pending: ReactNode;
  failed: (error: Error) => ReactNode;
  children: ReactNode;
}>) {
  return (
    <ErrorBoundary fallback={failed}>
      <Suspense fallback={pending}>{children}</Suspense>
    </ErrorBoundary>
  );
}

/**
 * For what the page can do without: `fallback` stands in while it loads, and
 * for good if it fails. Anything around the page that reads the graph needs
 * one of these, or a graph that won't load takes down the whole page, and
 * Settings with it. It takes no function, so a server component can use it.
 */
export function Spare({
  fallback = null,
  children,
}: Readonly<{ fallback?: ReactNode; children: ReactNode }>) {
  return (
    <Region pending={fallback} failed={() => fallback}>
      {children}
    </Region>
  );
}

export function Skeleton({ className = '' }: Readonly<{ className?: string }>) {
  return (
    <div
      aria-hidden
      className={`motion-safe:animate-pulse rounded bg-surface-hover ${className}`}
    />
  );
}
