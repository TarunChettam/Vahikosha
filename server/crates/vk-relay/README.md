# Vahikosha relay

Lets phones outside the office reach the office server without opening a port on the office
router. The office server connects out to the relay and keeps that connection; the relay joins
each phone to it. The phone's TLS session runs end to end with the office server, so the relay
forwards only encrypted bytes and holds no key that can read them.

## What protects what

| Check | Where |
|---|---|
| Phone trusts only its office's certificate (pinned at pairing) | phone |
| Office proves its certificate's key to the relay; its route id is derived from that certificate, so it can receive only phones asking for it | relay |
| Office trusts only relays signed by the relay CA it was given | office |
| Phone must show a device certificate issued by the office, not revoked, for a device still approved; checked before any request is read | office |
| Every signed-in request must use a session of that same device | office |
| Setup and pairing are refused from outside | office |
| Limits per address, per office, timeouts, pings | relay |

## Running one

    vahikosha-relay make-certs --host relay.example.in --out certs
    vahikosha-relay run --cert certs/relay.crt.pem --key certs/relay.key.pem --domain r.example.in \
                        --phones 0.0.0.0:443 --offices 0.0.0.0:7443

DNS: `relay.example.in` and the wildcard `*.r.example.in` point at the relay. Keep
`relay.key.pem` readable only by the account running it. Give `certs/ca.crt.pem` to office
servers (Owner: outside access settings, `PUT /w/{ws}/relay`).
