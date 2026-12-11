// Le groupe Facturation s'ouvre sur « Préparer le mois ».
import { redirect } from '@sveltejs/kit';
import type { PageLoad } from './$types';

export const load: PageLoad = () => {
  redirect(307, '/facturation/preparer');
};
