# The pairing relay

A small Cloudflare Worker that carries what the phone sends to the TV while
setting up. Messages are sealed with a key only the TV's QR code holds, so
it can't read them. It keeps one until the TV takes it, ten minutes at
most, and takes them from Encore's page only. (It replaced ntfy.sh, which
blocks sending from web pages.)

`docs/relay.js` is the phone's side, `src/pair.rs` the TV's.

```sh
npx wrangler dev -c relay/wrangler.toml --port 8787   # run it here
node --test relay/test.mjs                            # and test it
npx wrangler deploy -c relay/wrangler.toml            # publish it
```

Deploying needs `CLOUDFLARE_API_TOKEN` with **Workers Scripts: Edit** on the
account, and **Workers Routes: Edit** on gsaab.dev, and
`CLOUDFLARE_ACCOUNT_ID`. The TVs know the relay by its name,
`encore-relay.gsaab.dev`: keep that when moving it.
