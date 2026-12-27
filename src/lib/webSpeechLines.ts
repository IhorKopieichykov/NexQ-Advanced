import { pushTranscript } from "./ipc";

let last: Promise<void> = Promise.resolve();

/**
 * Sends a line Web Speech recognized to the backend, after the one before it has arrived. Commands run side by
 * side there, and an interim that overtakes its final would put the unfinished words back.
 */
export function sendWebSpeechLine(line: Parameters<typeof pushTranscript>[0]): void {
  last = last.then(() => pushTranscript(line)).catch(() => {});
}
