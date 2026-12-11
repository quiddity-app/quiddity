'use client';

import { FailurePage } from '@/components/failure-page';

export default function ErrorPage({ error }: Readonly<{ error: unknown }>) {
  return <FailurePage error={error} />;
}
