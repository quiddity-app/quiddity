import { AuditLogPage } from '@/components/audit';
import { ClientPage } from '@/components/client-page';

export default function AuditPage() {
  return (
    <ClientPage>
      <AuditLogPage />
    </ClientPage>
  );
}
