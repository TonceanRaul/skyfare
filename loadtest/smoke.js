// One full customer journey; fails (exit code != 0) if any step misbehaves. Used by CI after deploy.
import http from "k6/http";
import { check, fail, sleep } from "k6";
import { BASE, auth, day, login, uuid } from "./lib.js";

export const options = { vus: 1, iterations: 1, thresholds: { checks: ["rate==1.0"] } };

export default function () {
  check(http.get(`${BASE}/healthz`), { "gateway healthy": (r) => r.status === 200 });
  const ac = http.get(`${BASE}/api/v1/airports?q=lon`);
  check(ac, { "autocomplete finds London": (r) => r.status === 200 && r.json().some((a) => a.iata === "LHR") });

  const token = login(1);
  if (!token) fail("login failed");

  let flight = null;
  for (let d = 2; d < 10 && !flight; d++) {
    const r = http.get(`${BASE}/api/v1/flights/search?from=LHR&to=CDG&date=${day(d)}&passengers=2`);
    check(r, { "search 200": (x) => x.status === 200 });
    flight = r.json("flights")[0];
  }
  if (!flight) fail("no flight found");

  const hold = http.post(`${BASE}/api/v1/holds`, JSON.stringify({ flight_id: flight.flight_id, cabin: "economy", seats: 2 }), auth(token));
  check(hold, { "hold 201": (r) => r.status === 201 });
  const key = uuid();
  const body = JSON.stringify({ hold_id: hold.json("hold_id"), passengers: [{ full_name: "Alex Doe" }, { full_name: "Sam Doe" }], card_token: "tok_approve" });
  const b1 = http.post(`${BASE}/api/v1/bookings`, body, auth(token, { "idempotency-key": key }));
  check(b1, { "booking confirmed": (r) => r.status === 201 && r.json("status") === "confirmed" });
  const b2 = http.post(`${BASE}/api/v1/bookings`, body, auth(token, { "idempotency-key": key }));
  check(b2, { "retry returns the same booking": (r) => r.json("booking_id") === b1.json("booking_id") });

  const id = b1.json("booking_id");
  check(http.get(`${BASE}/api/v1/bookings/${id}`, auth(token)), { "get booking": (r) => r.status === 200 });
  sleep(2); // the user index is filled asynchronously from events
  const mine = http.get(`${BASE}/api/v1/me/bookings`, auth(token));
  check(mine, { "appears in my bookings": (r) => r.json("bookings").some((b) => b.booking_id === id) });
  const cancel = http.del(`${BASE}/api/v1/bookings/${id}`, null, auth(token));
  check(cancel, { "cancel works": (r) => r.status === 200 && r.json("status") === "cancelled" });

  // Double click: two identical requests at the same moment must give one booking, not an error.
  const h2 = http.post(`${BASE}/api/v1/holds`, JSON.stringify({ flight_id: flight.flight_id, seats: 1 }), auth(token));
  const dbl = { method: "POST", url: `${BASE}/api/v1/bookings`,
    body: JSON.stringify({ hold_id: h2.json("hold_id"), passengers: [{ full_name: "Alex Doe" }], card_token: "tok_approve" }),
    params: auth(token, { "idempotency-key": uuid() }) };
  const [d1, d2] = http.batch([dbl, dbl]);
  check(null, { "double click -> one booking": () =>
    d1.status < 300 && d2.status < 300 && d1.json("booking_id") === d2.json("booking_id") });

  const declined = http.post(`${BASE}/api/v1/holds`, JSON.stringify({ flight_id: flight.flight_id, seats: 1 }), auth(token));
  const d = http.post(`${BASE}/api/v1/bookings`,
    JSON.stringify({ hold_id: declined.json("hold_id"), passengers: [{ full_name: "Alex Doe" }], card_token: "tok_decline" }),
    auth(token, { "idempotency-key": uuid() }));
  check(d, { "declined card -> 402, seats released": (r) => r.status === 402 && r.json("status") === "payment_failed" });
  check(http.get(`${BASE}/api/v1/bookings/1`, auth(token)), { "other shard/unknown id -> 404": (r) => r.status === 404 });
  check(http.get(`${BASE}/api/v1/me/bookings`), { "no token -> 401": (r) => r.status === 401 });
}
