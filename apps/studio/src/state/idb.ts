import type { PersistedState } from "./types";

const DB_NAME = "openbim-studio";
const DB_VERSION = 1;
const STORE_NAME = "documents";
const DOC_KEY = "default";

function openDatabase(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    if (typeof indexedDB === "undefined") {
      reject(new Error("IndexedDB unavailable"));
      return;
    }
    const req = indexedDB.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_NAME)) {
        db.createObjectStore(STORE_NAME);
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("Failed to open IndexedDB"));
  });
}

let dbPromise: Promise<IDBDatabase> | null = null;
let writeChain: Promise<void> = Promise.resolve();

function getDb(): Promise<IDBDatabase> {
  if (!dbPromise) {
    dbPromise = openDatabase();
  }
  return dbPromise;
}

export async function loadPersistedState(): Promise<PersistedState | null> {
  try {
    const db = await getDb();
    return await new Promise<PersistedState | null>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readonly");
      const store = tx.objectStore(STORE_NAME);
      const req = store.get(DOC_KEY);
      req.onsuccess = () => {
        const value = req.result;
        if (value && typeof value === "object" && value.schema === 1 && Array.isArray(value.entities)) {
          resolve(value as PersistedState);
        } else {
          resolve(null);
        }
      };
      req.onerror = () => reject(req.error ?? new Error("Failed to read persisted document"));
    });
  } catch {
    return null;
  }
}

export function savePersistedState(state: PersistedState): Promise<void> {
  const run = async (): Promise<void> => {
    const db = await getDb();
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, "readwrite");
      const store = tx.objectStore(STORE_NAME);
      store.put(state, DOC_KEY);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error("Failed to save document"));
      tx.onabort = () => reject(tx.error ?? new Error("IndexedDB transaction aborted"));
    });
  };
  writeChain = writeChain.then(run, run).catch(() => {
    // Persistence errors degrade gracefully without crashing interactive editing.
  });
  return writeChain;
}
