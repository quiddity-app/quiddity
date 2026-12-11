'use client';

import './globals.css';
import { FailurePage } from '@/components/failure-page';

/** For what the root layout itself throws: the sidebars and the title wait for the graph there. */
export default function GlobalError({ error }: Readonly<{ error: unknown }>) {
  return (
    <html lang="en-GB">
      <body>
        <FailurePage error={error} />
      </body>
    </html>
  );
}
