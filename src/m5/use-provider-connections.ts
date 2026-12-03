import { useCallback, useEffect, useRef, useState } from "react";
import type { ConnectionsView } from "./model-availability.ts";
import { CONNECTIONS_CHANGED, PROVIDER_AUTH_CHANGED, readConnections } from "./provider-connections.ts";

/**
 * The agents' connections, followed as they change: null until first read,
 * "unavailable" when they could not be read. The second value reads them again
 * (after a refused request, for instance).
 */
export function useProviderConnections(enabled: boolean): [ConnectionsView, () => void] {
  const [connections, setConnections] = useState<ConnectionsView>(null);
  const generation = useRef(0);
  const read = useCallback(() => {
    const epoch = ++generation.current;
    void readConnections().then(
      value => { if (generation.current === epoch) setConnections(value); },
      () => { if (generation.current === epoch) setConnections("unavailable"); },
    );
  }, []);
  useEffect(() => {
    if (!enabled) return;
    read();
    window.addEventListener(CONNECTIONS_CHANGED, read);
    window.addEventListener(PROVIDER_AUTH_CHANGED, read);
    return () => { generation.current++; window.removeEventListener(CONNECTIONS_CHANGED, read); window.removeEventListener(PROVIDER_AUTH_CHANGED, read); };
  }, [enabled, read]);
  return [connections, read];
}
