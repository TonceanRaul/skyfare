import http from "k6/http";
import { check } from "k6";

export const BASE = __ENV.BASE_URL || "http://localhost:8080";
export const USERS = Number(__ENV.SEEDED_USERS || 5000);
const JSON_HDR = { "content-type": "application/json" };

// Popular routes from the seeded network (hub <-> hub and hub <-> spoke).
export const ROUTES = [
  ["LHR", "CDG"], ["CDG", "LHR"], ["LHR", "JFK"], ["JFK", "LHR"], ["FRA", "OTP"], ["OTP", "FRA"],
  ["AMS", "MAD"], ["MUC", "IST"], ["IST", "DXB"], ["DXB", "SIN"], ["CDG", "FCO"], ["FRA", "LHR"],
  ["MAD", "LIS"], ["AMS", "BCN"], ["MUC", "VIE"], ["FCO", "ATH"], ["IST", "OTP"], ["LHR", "DUB"],
];

export function day(offset) {
  return new Date(Date.now() + offset * 864e5).toISOString().slice(0, 10);
}

export function pick(a) { return a[Math.floor(Math.random() * a.length)]; }

export function login(userNo) {
  const r = http.post(`${BASE}/api/v1/auth/login`,
    JSON.stringify({ email: `user${userNo}@example.com`, password: "password123" }),
    { headers: JSON_HDR, tags: { name: "login" } });
  check(r, { "login 200": (x) => x.status === 200 });
  return r.status === 200 ? r.json("access_token") : null;
}

export function auth(token, extra = {}) {
  return { headers: { ...JSON_HDR, authorization: `Bearer ${token}`, ...extra } };
}

export function uuid() {
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g, (c) => {
    const r = (Math.random() * 16) | 0;
    return (c === "x" ? r : (r & 0x3) | 0x8).toString(16);
  });
}
