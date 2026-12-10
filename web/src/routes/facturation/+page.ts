// Le groupe Facturation s'ouvre sur la liste des factures émises.
import { redirect } from '@sveltejs/kit';
import type { PageLoad } from './$types';

export const load: PageLoad = () => {
  redirect(307, '/facturation/factures');
};
