/** Mergeyard's pixel character set, selected consistently by Project name. */

// Each row is the left half of a 16 × 16 picture; the right half mirrors it.
// b body, d shade, h highlight (left side only), l light, m mask, w eye, o accent
const characters = [
  // Bird
  "......bb .....bbb ....bbbb ...bhhbb ...bbbbb ..bbbbbb ..mmmmmm .bmwwmmm .bmwwmmo .bmmmmoo ..mmmmmm ..dddddd ..bbblll ..bbblll ...bb.ll ...oo...",
  // Cat
  "........ ..b..... ..bb.... ..bob... ..bbbbbb .bbhhbbb .bbbbbbb .mmmmmmm .mmwwmmm .mmwwmmo .bmmmmmm .bbbbbbb ..dddddd ...bblll ...bblll ...bb...",
  // Bear
  "........ .bbb.... .bobb... .bbbbbbb ..bhhbbb .bbbbbbb .bbbbbbb .mmmmmmm .mmwwmmm .mmwwmml .bmmmlll .bbbbllo ..dddddl ..bbbbbb ..bbbbbb ...bb...",
  // Robot
  ".......o .......o .......d ..bbbbbb .bhhbbbb .bbbbbbb .bmmmmmm obmwwwmm obmwwwmm obmmmmmm .bmmmooo .bbbbbbb ..dddddd ....bbbb ...bbbll ...bb.bb",
  // Ghost
  "........ .....bbb ...bbbbb ..bhhbbb ..bhbbbb .bbbbbbb .bmmmmmm .bmwwmmm .bmwwmmm .bmmmmmm .bbbbbbb .bbbbboo .bbbbbbb .ddbbbdd .dd.bb.d .d...b..",
  // Frog
  "........ ..bbb... .bbbbb.. .bwwwb.. .bwmwbbb .bwwwbbb .bbbbbbb bbhhbbbb bbbbbbbb bmmmmmmm bbmmoooo .bbmmmmm ..dddddd ..bbblll .bbbblll .bb.b...",
  // Octopus
  "........ .....bbb ...bbbbb ..bhhbbb ..bhbbbb .bbbbbbb .bmmmmmm .bmwwmmm .bmwwmmm .bmmmmmm ..bbbbbo ..dddddd .bbbbbbb bb.bb.bb b..b..b. .oo.o..o",
  // Owl
  "........ .bb..... .bbb..bb .bbbbbbb ..bbhhbb .bmmmmmb .mwwwmmm .mwmwmmo .mwwwmmo .bmmmmmo .bbbbbbb bbbbllll bbdbldll .bdbllll ..bbbbll ...oo...",
  // Rabbit
  "...bb... ..bobb.. ..bobb.. ..bobb.. ...bbbbb ..bhhbbb .bbbbbbb .mmmmmmm .mmwwmmm .mmwwmmo .bmmmmmm .bbbbbll ..ddddll ...bblll ..bbblll ..bbb...",
  // Fox
  ".b...... .bb..... .bmb.... .bmbb... .bbbbbbb .bbhhbbb bbbbbbbb bmmmmmmm bmmwwmmm llmwwmmm lllmmmll .lllllmm ..llllmm ...ddddd ...bblll ...bb...",
  // Mushroom
  "........ .....bbb ...bbbbb ..bbllbb .bbblllb .bbbllbb bbbbbbbb bbllbbbb bddddddd ..mmmmmm ..mwwmmm ..mwwmmm ..mmmmoo ..llllll ...lllll ...ll...",
  // Alien
  "..o..... ..oo.... ...d.... ...dbbbb ..bbbbbb .bhhbbbb .bbbbbbb .bmmmmmm .bmmmmww .bmmmmww .bmmmmww .bbbbbbb ..bbbboo ...ddddd ...bbbbb ...bb...",
  // Panda
  "........ .mmm.... .mmmllll ..llllll .lllllll .lllllll .lmmmlll .lmwwmll .lmwwmlm .lmmmlll .lllllll ..llllll ..dddddd .bbbbbbb .bb.llll .mm.....",
  // Pig
  "........ .bb..... .bbb.... .dbbbbbb ..bhhbbb .bbbbbbb .bbbbbbb .mmmmmmm .mmwwmmm .mmwwmoo .bmmmomo .bbbbooo ..dddddd ..bbbbbb ..bbbbbb ..bb....",
  // Dog
  "........ ........ ...bbbbb ..bhhbbb .dbbbbbb ddbbbbbb ddmmmmmm ddmwwmmm ddmwwmll ddmmmlmm .dbblllm ..bbblll ..oooooo ..bbblll ..bbblll ..bb....",
  // Crab
  "........ bb...... b.b..... bbb..... .b...... .b.bbbbb .bbhhbbb ..bbbbbb .bmmmmmm bbmwwmmm bbmwwmmm .bmmmmmo ..bbbbbb .ddddddd .d.d.d.. d..d.d..",
  // Bee
  "....o... .....m.. ......m. ...bbbbb ..bhhbbb ..bbbbbb ..mmmmmm l.mwwmmm llmwwmmm llmmmmoo llbbbbbb .lmmmmmm ..bbbbbb ..mmmmmm ...bbbbb ......mm",
  // Dragon
  ".o...... .oo....o ..oo..oo ..bbbbbb .bhhbbbb .bbbbbbb .mmmmmmm .mmwwmmm .mmwwmmm .bmmmmmm .bbbbbbb .bbbdbbb d.bwbwbb dd.bblll .dbbblll ..bb....",
  // Cactus
  "......oo .....ooo ......bb ....bbbb ...bhhbb b..bbbbb bb.bbbbb bb.mmmmm bbbmwwmm .bbmwwmm ...mmmmo ...bbbbb ...bdbbb ...bbbdb ..oooooo ...ooooo",
  // Pumpkin
  "......dd .......d ...bbbbb ..bhbbdb .bhbbbdb .bbbbbdb bbbbbbdb bmmmmmmm bmmwwmmm bmmwwmmm bmmmmmmo bbbbbbdb bbmommom .bbmmmmm ..bbbbdb ...bbbbb",
  // Skeleton
  "...bbbbb ..bbbbbb .bbhhbbb .bbbllll .bblllll .bllllll .blmmmll .blmwmll .blmmmlm .bllllll .bblllll .bblmlml .bbblmlm ..dddddd .bbbbbbb .bb.bb..",
  // Wizard
  ".......b ......bb .....bbb ....bhbb ....bbbo ...bbbbb ...ooooo bbbbbbbb .ddddddd ..mmmmmm ..mwwmmm ..mwwmmo ..llllll ..llllll ...lllll .....lll",
  // Lion
  "...ddddd ..dddddd .ddddddd .ddbbbbb ddbhhbbb ddbbbbbb ddmmmmmm ddmwwmmm ddmwwmoo ddmmmlll .ddbllll .dddbbbb ..dddddd ..bbblll ..bbblll ..bb....",
  // Astronaut
  "........ ...lllll ..llllll .lllllll .llbbbbb .lbmmmmm .lbmmmmm olbmwwmm olbmwwmm olbmmmmm .lbbbbbb .lllllll ..dddddd .lllbbol .lllllll ..ll....",
].map((rows) => rows.split(" "));

// Body, shade, highlight and accent
const colors = [
  ["#e0508a", "#a33766", "#f59bbf", "#f08a34"],
  ["#35b08f", "#1f7a63", "#8fe0c9", "#f5b63d"],
  ["#5f83ee", "#3f59b4", "#abc0ff", "#f59a4a"],
  ["#eb8a3c", "#ae5c1f", "#ffc793", "#5a3df0"],
  ["#9a6be8", "#6b45ad", "#cfb3ff", "#f5b63d"],
  ["#35a7d4", "#1f7398", "#94dcf7", "#f07b52"],
  ["#dc5650", "#9c3632", "#f8a5a0", "#f7bd45"],
  ["#8fb53c", "#628024", "#cde58e", "#ef7d3b"],
] as const;

/** Match Mergeyard's case-insensitive character and palette selection. */
function numberOf(name: string) {
  let hash = 19;
  for (const ch of name.toLowerCase())
    hash = Math.imul(hash ^ ch.codePointAt(0)!, 16777619);
  hash = Math.imul(hash ^ (hash >>> 15), 2246822507);
  return (hash ^ (hash >>> 13)) >>> 0;
}

/** One path per color: every run of equal pixels in a row is a rectangle. */
function draw(rows: string[]) {
  const paths: Record<string, string> = {};
  rows.forEach((half, y) => {
    const row = half + [...half].reverse().join("").replaceAll("h", "b");
    for (const run of row.matchAll(/([a-z])\1*/g))
      paths[run[1]!] =
        (paths[run[1]!] ?? "") +
        `M${run.index} ${y}h${run[0].length}v1h-${run[0].length}z`;
  });
  return Object.entries(paths);
}
const drawings = characters.map(draw);

export function ProjectAvatar({ name }: { name?: string | undefined }) {
  if (name === undefined) return <span className="project-avatar" aria-hidden="true">–</span>;
  const n = numberOf(name);
  const [body, shade, highlight, accent] =
    colors[Math.floor(n / characters.length) % colors.length]!;
  const fill: Record<string, string> = {
    b: body,
    d: shade,
    h: highlight,
    l: "#fbeedd",
    m: "#2c1a22",
    w: "#fff",
    o: accent,
  };
  return (
    <svg className="project-avatar project-character" viewBox="-2 -2 20 20" aria-hidden="true">
      <circle cx="8" cy="8" r="10" fill={body} opacity=".28" />
      <g shapeRendering="crispEdges">
        {drawings[n % drawings.length]!.map(([key, d]) => (
          <path key={key} d={d} fill={fill[key]} />
        ))}
      </g>
    </svg>
  );
}
