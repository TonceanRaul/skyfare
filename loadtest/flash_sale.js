// Flash sale: VUS customers try to grab the last seats of ONE flight at the same instant.
// Correct result: successful holds == seats that were available, never more (no overselling),
// and every other request gets a clean 409, not an error. Verify in the database afterwards with
// scripts/verify-inventory.sh.
import http from "k6/http";
import { check, fail } from "k6";
import { Counter } from "k6/metrics";
import { BASE, USERS, auth, day, login } from "./lib.js";

const VUS = Number(__ENV.VUS || 300);
const won = new Counter("seats_won");
const soldOut = new Counter("sold_out_409");

export const options = {
  scenarios: { rush: { executor: "per-vu-iterations", vus: VUS, iterations: 1, maxDuration: "2m" } },
  thresholds: { "checks": ["rate==1.0"] },
};

export function setup() {
  // Pick a flight DAY days out (default 10) on a busy route and log in all buyers up front.
  const r = http.get(`${BASE}/api/v1/flights/search?from=LHR&to=CDG&date=${day(Number(__ENV.DAY || 10))}`);
  const f = r.json("flights")[0];
  if (!f) fail("no flight found: seed the data first");
  console.log(`flash sale on flight ${f.flight_id} (${f.flight_no}), ${f.economy_available} economy seats available`);
  const tokens = [];
  for (let i = 0; i < VUS; i++) tokens.push(login(1 + ((i * 7919) % USERS)));
  return { flight: f, tokens };
}

export default function (data) {
  const token = data.tokens[__VU - 1];
  const r = http.post(`${BASE}/api/v1/holds`, JSON.stringify({ flight_id: data.flight.flight_id, cabin: "economy", seats: 1 }),
    { ...auth(token), responseCallback: http.expectedStatuses(201, 409) });
  if (r.status === 201) won.add(1);
  if (r.status === 409) soldOut.add(1);
  check(r, { "201 (got a seat) or 409 (sold out), never 5xx": (x) => x.status === 201 || x.status === 409 });
}

export function teardown(data) {
  console.log(`seats available before the sale: ${data.flight.economy_available}. ` +
    `Check: seats_won must equal min(${data.flight.economy_available}, ${VUS}).`);
}
