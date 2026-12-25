import { hubRequest } from './hubRequest.ts';

export const signInRoute = '/api/v1/admin/sign-in-links';

export interface Links {
  version: string;
  issuer: string | null;
  links: { email: string; role: string; issuer: string; subject: string; linked: number }[];
  removed_people: number;
  removed_people_full: boolean;
}

export interface LinkChange {
  email: string;
  version: string;
  issuer: string;
  subject?: string;
}

export function reviewLink(data: Links, owner: string | undefined, address: string, subject?: string): LinkChange {
  const email = address.trim();
  if (!data.issuer || !data.version) throw Error('Set up the sign-in proxy on the hub computer first.');
  if (!owner || !email || email.toLowerCase() === owner.toLowerCase()) {
    throw Error('Manage your own company sign-in in Profile.');
  }
  if (subject === undefined && !data.links.some(row => row.email === email)) throw Error('Check this account again.');
  if (subject !== undefined && (!subject.trim() || subject.trim() !== subject)) throw Error('Check the exact subject with the member.');
  return { version: data.version, email, subject, issuer: data.issuer };
}

export function changeLink({ version, email, subject }: LinkChange) {
  return hubRequest<Links>(signInRoute, subject === undefined
    ? { method: 'DELETE', body: { version, email } }
    : { method: 'POST', body: { version, email, subject } });
}
