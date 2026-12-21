import { startDashboard } from "../index.js";
import { createFixtureTransport, parseFixtureScenario } from "../transport/fixture/fixture-transport.js";

/** Entry point for the fixture build: plays in-memory data through the
    transport seam. A daemon entry point will sit next to this one and pass a
    daemon transport to the same `startDashboard`; no view changes. */
const scenario = parseFixtureScenario(new URLSearchParams(window.location.search).get("fixture"));
startDashboard(createFixtureTransport({ scenario }));
