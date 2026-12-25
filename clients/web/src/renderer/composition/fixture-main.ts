import { startDashboard } from "../index.js";
import { createTerminalViewers } from "../terminal/terminal-viewer.js";
import { createFixtureTerminalSource } from "../transport/fixture/fixture-terminal.js";
import { parseFixturePrograms } from "../transport/fixture/fixture-agent-setup.js";
import { parseFixtureDocker } from "../transport/fixture/fixture-docker.js";
import { parseFixtureGitHub } from "../transport/fixture/fixture-github.js";
import { parseFixtureRegistries } from "../transport/fixture/fixture-package-registries.js";
import { parseFixtureHealth } from "../transport/fixture/fixture-health.js";
import { createFixtureTransport, parseFixtureScenario } from "../transport/fixture/fixture-transport.js";

/** Entry point for the fixture build (dist-fixture/): plays in-memory data
    through the transport seam. The daemon entry point (daemon-main.tsx)
    sits next to this one and puts its sign-in gate in front of the same App;
    no view changes. */
const query = new URLSearchParams(window.location.search);
const scenario = parseFixtureScenario(query.get("fixture"));
startDashboard(createFixtureTransport({ scenario, health: parseFixtureHealth(query.get("health")), docker: parseFixtureDocker(query.get("docker")), github: parseFixtureGitHub(query.get("github")), slackRefuses: query.get("slack") === "refused", registries: parseFixtureRegistries(query.get("registries")), programs: parseFixturePrograms(query.get("programs")) }), createTerminalViewers(createFixtureTerminalSource()));
