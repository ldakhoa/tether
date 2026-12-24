import { useState } from 'react';
import { picturePath } from './profileSettings.ts';
import { useHubRead } from './HubPanel.tsx';

export function MemberPicture({ name, picture, large }: { name: string; picture?: string | null; large?: boolean }) {
  const [failed, fail] = useState('');
  const path = picturePath(picture);
  const size = large ? 40 : 28;
  return <span aria-hidden className={'grid shrink-0 place-items-center overflow-hidden rounded-full bg-muted font-medium '
    + (large ? 'size-10 text-base' : 'size-7 text-xs')}>
    {path && failed !== path ? <img alt="" width={size} height={size} src={path} className="size-full object-cover"
      referrerPolicy="no-referrer" onError={() => fail(path)} /> : Array.from(name)[0]?.toUpperCase()}
  </span>;
}

export function MenuPicture({ member, name }: { member: string; name: string }) {
  const read = useHubRead<{ pictures: { member_id: string; picture: string }[] }>('/api/v1/people/pictures', 0);
  const picture = read.result?.value?.pictures?.find(item => item.member_id === member)?.picture;
  return <MemberPicture name={name} picture={picture} />;
}
