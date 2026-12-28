import { controlErrorMessage } from "../control-error.js";

/// Starts every run in turn. One that cannot start never keeps the others from
/// starting; the returned message names each one that failed.
export async function startRunBatch<Run extends { name: string }>(
  runs: readonly Run[],
  start: (run: Run) => Promise<string | undefined>,
): Promise<string | undefined> {
  const failures: string[] = [];
  for (const run of runs) {
    let failure: string | undefined;
    try {
      failure = await start(run);
    } catch (error) {
      failure = controlErrorMessage(error);
    }
    if (failure) failures.push(`${run.name} could not start: ${failure}`);
  }
  return failures.length > 0 ? failures.join("; ") : undefined;
}
