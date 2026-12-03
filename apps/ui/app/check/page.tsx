import { ClientPage } from '@/components/client-page';
import { ConsistencyCheck } from '@/components/debugging';

export default function CheckPage() {
  return (
    <ClientPage>
      <ConsistencyCheck />
    </ClientPage>
  );
}
