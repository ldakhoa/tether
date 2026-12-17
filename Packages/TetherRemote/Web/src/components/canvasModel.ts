// The canvas's state as the page keeps it: whether it shows, which devices are on it and where they
// stand. The sidebar's row menu, the title bar and the canvas itself all change it, so it lives
// above them; the geometry is in lib/canvas.ts.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  FirstShapes, addRefusal, arrange, bodyPoints, initialMembers, keepListed, memberBox, placeNew, readCanvasActive,
  readCanvasState, removeMember, replaceMember, saveCanvasActive, saveCanvasState,
} from '../lib/canvas.ts';
import type { Body, CanvasMember, CanvasState, DeviceShapeHint } from '../lib/canvas.ts';
import type { Device, Point } from '../types.ts';

const storage = (): Storage | null => {
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null;
  }
};

const EMPTY: CanvasState = { members: [], seeded: false };

/**
 * `hostId` is the Mac the page is connected to, null until it is known: each Mac keeps its own
 * canvas, and nothing is read, kept or seeded before the page knows which one it is. The page
 * passes the key it files the Mac under (`HostConfig.storageKey`), which under a fleet hub
 * includes the Mac's folder on the hub.
 */
export function useCanvasModel(
  hostId: string | null, devices: Device[], devicesReady: boolean, showsFrame: boolean, openSingle: boolean,
) {
  const [state, setState] = useState<CanvasState>(() => (hostId ? readCanvasState(storage(), hostId) : EMPTY));
  const [loadedFor, setLoadedFor] = useState(hostId);
  if (loadedFor !== hostId) {
    setLoadedFor(hostId);
    setState(hostId ? readCanvasState(storage(), hostId) : EMPTY);
  }
  const ready = devicesReady && hostId !== null && loadedFor === hostId;
  const [active, setActiveState] = useState(() => !openSingle && readCanvasActive(storage()));
  /** Each device's shape as its mirror last reported it, so a turned iPad is placed as it is drawn. */
  const shapes = useRef(new Map<string, DeviceShapeHint>());
  const firstShapes = useRef(new FirstShapes());
  const devicesRef = useRef(devices);
  devicesRef.current = devices;

  useEffect(() => {
    if (hostId && loadedFor === hostId) saveCanvasState(storage(), hostId, state);
  }, [hostId, loadedFor, state]);

  const setActive = useCallback((next: boolean) => {
    setActiveState(next);
    saveCanvasActive(storage(), next);
  }, []);

  const body = useCallback((id: string): Body => {
    const device = devicesRef.current.find((entry) => entry.id === id);
    return device ? bodyPoints(device, shapes.current.get(id) ?? null, showsFrame) : { width: 400, height: 860, radius: 0, corners: [0, 0, 0, 0] };
  }, [showsFrame]);

  // A device the host no longer lists drops off; until the list arrives, every member stays.
  useEffect(() => {
    if (!ready) return;
    setState((prev) => {
      const members = keepListed(prev.members, devices);
      return members === prev.members ? prev : { ...prev, members };
    });
  }, [devices, ready]);

  // Shown for the first time with nothing on it, it takes the running devices.
  useEffect(() => {
    if (!active || !ready || state.seeded) return;
    const ids = state.members.length ? [] : initialMembers(devices);
    if (ids.length) firstShapes.current.arranged(ids.filter((id) => !shapes.current.has(id)));
    setState((prev) => ({
      seeded: true,
      members: prev.members.length ? prev.members : arrange(ids.map((id) => ({ id, body: body(id) }))),
    }));
  }, [active, ready, state.seeded, state.members.length, devices, body]);

  /** Puts a device on the canvas, at `at` when it was dropped there; the reason it cannot be when it is full. */
  const membersRef = useRef(state.members);
  membersRef.current = state.members;
  const add = useCallback((device: Device, at?: Point): string | null => {
    if (membersRef.current.some((member) => member.id === device.id)) return null;
    const refusal = addRefusal(membersRef.current);
    if (refusal) return refusal;
    firstShapes.current.touched();
    setState((prev) => {
      if (prev.members.some((member) => member.id === device.id) || addRefusal(prev.members)) return prev;
      const boxes = prev.members.map((member) => memberBox(member, body(member.id)));
      return { seeded: true, members: [...prev.members, placeNew(device.id, body(device.id), boxes, at)] };
    });
    return null;
  }, [body]);

  const remove = useCallback((id: string) => {
    firstShapes.current.touched();
    setState((prev) => ({ ...prev, seeded: true, members: removeMember(prev.members, id) }));
  }, []);

  const update = useCallback((member: CanvasMember) => {
    firstShapes.current.touched();
    setState((prev) => ({ ...prev, members: replaceMember(prev.members, member) }));
  }, []);

  /** Puts every device back in one tidy row, as drawn now. */
  const tidy = useCallback(() => {
    setState((prev) => ({
      ...prev,
      members: arrange(prev.members.map((member) => ({ id: member.id, body: body(member.id) }))),
    }));
  }, [body]);

  const shapeOf = useCallback((id: string) => shapes.current.get(id), []);

  const noteShape = useCallback((id: string, shape: DeviceShapeHint | null) => {
    const first = Boolean(shape) && !shapes.current.has(id);
    if (shape) shapes.current.set(id, shape);
    else shapes.current.delete(id);
    if (first && firstShapes.current.shaped(id)) tidy();
  }, [tidy]);

  const memberIds = useMemo(() => new Set(state.members.map((member) => member.id)), [state.members]);
  const isMember = useCallback((id: string | null) => Boolean(id && memberIds.has(id)), [memberIds]);

  return useMemo(() => ({
    active,
    setActive,
    members: state.members,
    isMember,
    add,
    remove,
    update,
    tidy,
    body,
    shapeOf,
    noteShape,
  }), [active, setActive, state.members, isMember, add, remove, update, tidy, body, shapeOf, noteShape]);
}

export type CanvasModel = ReturnType<typeof useCanvasModel>;
