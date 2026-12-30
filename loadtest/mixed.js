// Realistic traffic mix. Read-heavy like every travel site: ~90% searches, ~8% bookings.
//   STAGES=short (default, ~3 min) or long (~10 min)
import http from "k6/http";
import { check, sleep } from "k6";
import { BASE, ROUTES, USERS, auth, day, login, pick, uuid } from "./lib.js";

const SHORT = [{ duration: "30s", target: 50 }, { duration: "1m", target: 200 }, { duration: "1m", target: 200 }, { duration: "30s", target: 0 }];
const LONG = [{ duration: "1m", target: 100 }, { duration: "3m", target: 400 }, { duration: "4m", target: 400 }, { duration: "2m", target: 0 }];

export const options = {
  scenarios: { mixed: { executor: "ramping-vus", stages: __ENV.STAGES === "long" ? LONG : SHORT, gracefulRampDown: "10s" } },
  thresholds: {
    "http_req_failed{expected:yes}": ["rate<0.01"],
    "http_req_duration{name:search}": ["p(95)<250"],
    "http_req_duration{name:hold}": ["p(95)<300"],
    "http_req_duration{name:book}": ["p(95)<800"],
  },
};

const ok = { responseCallback: http.expectedStatuses(200, 201, 402, 409) };
let token = null;

export default function () {
  if (!token) token = login(1 + Math.floor(Math.random() * USERS));
  const [from, to] = pick(ROUTES);
  const date = day(1 + Math.floor(Math.random() * 30));
  const r = http.get(`${BASE}/api/v1/flights/search?from=${from}&to=${to}&date=${date}`, { tags: { name: "search", expected: "yes" } });
  check(r, { "search 200": (x) => x.status === 200 });
  const flights = r.status === 200 ? r.json("flights") : [];

  const roll = Math.random();
  if (roll < 0.05 && flights.length) {
    http.get(`${BASE}/api/v1/flights/${pick(flights).flight_id}`, { tags: { name: "flight", expected: "yes" } });
  } else if (roll < 0.13 && flights.length && token) {
    const f = pick(flights);
    const seats = 1 + Math.floor(Math.random() * 2);
    const h = http.post(`${BASE}/api/v1/holds`, JSON.stringify({ flight_id: f.flight_id, cabin: "economy", seats }),
      { ...auth(token), tags: { name: "hold", expected: "yes" }, ...ok });
    if (h.status === 201) {
      const pax = Array.from({ length: seats }, (_, i) => ({ full_name: `Load Test ${i + 1}` }));
      const b = http.post(`${BASE}/api/v1/bookings`, JSON.stringify({ hold_id: h.json("hold_id"), passengers: pax, card_token: "tok_visa" }),
        { ...auth(token, { "idempotency-key": uuid() }), tags: { name: "book", expected: "yes" }, ...ok });
      check(b, { "booking done": (x) => [201, 202, 402].includes(x.status) });
    }
  } else if (roll < 0.15 && token) {
    http.get(`${BASE}/api/v1/me/bookings`, { ...auth(token), tags: { name: "my_bookings", expected: "yes" } });
  }
  sleep(Math.random() * 1.5); // think time
}
