import { useEffect, useRef, useState } from 'react';
import { Trash2 } from 'lucide-react';
import { DeviceGlyphLight } from '../../../../TetherWebShared/DeviceGlyph.tsx';
import { NewSimulatorDialog } from '../components/NewSimulatorDialog.tsx';
import { Sidebar, type DeviceAction } from '../components/Sidebar.tsx';
import { DialogFooter, DialogHeader, useModal } from '../ui/MacDialog.tsx';
import { models, previewCatalog, sidebarDevice, type Simulator, type Simulators } from './simulators.ts';

interface PreviewSidebarProps {
  list: Simulators;
  active: Simulator;
  busy: boolean;
  shown: boolean;
  drawer: boolean;
  onHide: () => void;
  onSettings: () => void;
  onResize: (event: React.PointerEvent<HTMLDivElement>) => void;
  onSelect: (id: string) => void;
  onCreate: (model: string, name: string) => void;
  onStart: (id: string) => void;
  onShutdown: () => void;
  onRemove: () => void;
}

export function PreviewSidebar({
  list, active, busy, shown, drawer, onHide, onSettings, onResize, onSelect, onCreate, onStart, onShutdown, onRemove,
}: PreviewSidebarProps) {
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState(false);
  const dialog = useModal(removing);
  const nav = useRef<HTMLElement>(null);
  const hide = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (drawer && shown) hide.current?.focus({ preventScroll: true });
  }, [shown, drawer]);

  function actions(id: string): DeviceAction[] {
    if (id !== active.id) return [{ label: 'Select', onClick: () => onSelect(id) }];
    const stopped = active.phase === 'shutdown';
    const items: DeviceAction[] = [
      stopped ? { label: 'Start', disabled: busy, onClick: () => onStart(id) }
        : { label: 'Shut Down', disabled: busy, onClick: onShutdown },
    ];
    if (id !== list.items[0].id) items.push('separator',
      { label: 'Delete Simulator…', disabled: busy, destructive: true, onClick: () => setRemoving(true) });
    return items;
  }

  return (
    <>
      <DeviceGlyphLight className="visually-hidden" />
      <Sidebar local hostName="Tether Preview" devices={list.items.map(sidebarDevice)}
        selectedId={active.id} liveId={active.phase === 'running' ? active.id : null}
        shown={shown} compact={drawer} onHide={onHide} onOpenSettings={onSettings}
        sidebarRef={nav} hideButtonRef={hide} onResizeStart={onResize}
        onNewSimulator={() => setAdding(true)} onSelect={onSelect} onBoot={device => onStart(device.id)}
        deviceActions={device => actions(device.id)}
        rowInfo={device => {
          const sim = list.items.find(item => item.id === device.id)!;
          const status = sim.phase === 'shutdown' ? 'Shut Down' : sim.phase === 'running' ? 'Running' : 'Ready';
          return { sessionText: (sim.name === models[sim.model] ? '' : models[sim.model] + ' · ') + status };
        }} />
      <NewSimulatorDialog open={adding} onClose={() => setAdding(false)} previewCatalog={previewCatalog}
        onCreatePreview={(model, name) => {
          if (list.items.some(item => item.name.toLowerCase() === name.trim().toLowerCase())) {
            throw new Error('Choose another name. A simulator with that name already exists in this tab.');
          }
          onCreate(model, name.trim());
          setAdding(false);
        }} />
      <dialog ref={dialog} className="dialog" aria-labelledby="remove-simulator" onClose={() => setRemoving(false)}>
        <form className="flex flex-col gap-4" onSubmit={event => {
          event.preventDefault();
          setRemoving(false);
          onRemove();
        }}>
          <DialogHeader id="remove-simulator" title={'Delete ' + active.name + '?'}
            subtitle="This removes the browser simulator, its app state and unsaved notes from this tab. Saved files stay on the server." />
          <DialogFooter action="Delete" ready={!busy} onClose={() => setRemoving(false)} destructiveIcon={Trash2} />
        </form>
      </dialog>
    </>
  );
}
