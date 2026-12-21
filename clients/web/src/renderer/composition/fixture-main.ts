import { startDashboard } from "../index.js";
import { createFixtureTransport, parseFixtureScenario } from "../transport/fixture/fixture-transport.js";

/** Entry point for the fixture build (dist-fixture/): plays in-memory data
    through the transport seam. The daemon entry point (daemon-main.tsx)
    sits next to this one and puts its sign-in gate in front of the same App;
    no view changes. */
const scenario = parseFixtureScenario(new URLSearchParams(window.location.search).get("fixture"));
startDashboard(createFixtureTransport({ scenario }));
