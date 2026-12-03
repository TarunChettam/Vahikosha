# Put Vahikosha online (Oracle Cloud, Mumbai)

This sets up `https://app.vahikosha.in` on an Oracle Cloud "Always Free" virtual machine in
Mumbai. It takes about 30 minutes, most of it waiting for the build.

What runs on the machine:

| Part | What it does |
| --- | --- |
| `vahikosha.service` | The Vahikosha server. Listens on this machine only (127.0.0.1:8480). Keeps the encrypted database in `/var/lib/vahikosha`. Makes a backup every day. |
| Caddy | Faces the internet on ports 80 and 443. Gets and renews the HTTPS certificate by itself. |
| `vahikosha-offsite.timer` | Every night, copies the encrypted backups to Oracle Object Storage, a separate place from the machine's disk. |

The database key is sealed with the machine's own systemd key (`/etc/credstore.encrypted/vk-db-key`)
and is only ever decrypted into memory for the Vahikosha service. Backups do not depend on that key:
they open only with the Owner's **recovery code** shown once during setup.

## 1. Things only you can do

1. **Domain.** Buy `vahikosha.in` (any registrar).
2. **Oracle Cloud account.** Sign up at cloud.oracle.com with home region **India West (Mumbai)**.
   The home region cannot be changed later.
3. **The machine.** Compute › Instances › Create instance:
   - Image: **Ubuntu 24.04** (not "Minimal").
   - Shape: **Ampere A1 Flex**, 2 OCPUs and 12 GB memory (inside the free allowance). If Mumbai
     has no Ampere capacity that day, `VM.Standard.E2.1.Micro` also works but builds slowly.
   - Networking: a public IPv4 address.
   - Add your SSH public key and keep the private key safe.
4. **Open the ports in Oracle's network.** Networking › Virtual cloud networks › your network ›
   Security lists › Default › Add ingress rules: source `0.0.0.0/0`, TCP, destination ports `80`
   and `443`.
5. **Point the domain at the machine.** At your registrar's DNS, add `A` records for
   `app.vahikosha.in` and `vahikosha.in` with the machine's public IP address.

## 2. Install

Connect with SSH (`ssh ubuntu@<public IP>`), then:

```
git clone https://github.com/TarunChettam/Vahikosha.git
cd Vahikosha
sudo deploy/oracle/install.sh --domain app.vahikosha.in --root-domain vahikosha.in --email <your email>
```

**Small free machine (VM.Standard.E2.1.Micro, 1 GB).** It is too small to build Vahikosha. Build
on any x86_64 Ubuntu 24.04 machine with `deploy/oracle/make-bundle.sh`, copy the
`vahikosha-bundle-<commit>.tar.gz` to the server, then:

```
tar xzf vahikosha-bundle-*.tar.gz -C ~
sudo deploy/oracle/install.sh --prebuilt ~/vahikosha-bundle --domain app.vahikosha.in --root-domain vahikosha.in --email <your email>
```

The script adds 2 GB of swap on small machines by itself.

**A different domain for now.** Any domain works, for example `--domain app.vahikosha.space
--root-domain vahikosha.space`. To move later, point the new domain's DNS at the machine and run
the install again with the new names. Nothing in the data depends on the domain; people sign in
once on the new address.

The email is only given to Let's Encrypt for certificate notices. If the repository is private,
clone it with a GitHub access token or a deploy key.

At the end the script prints a **setup code**. Open `https://app.vahikosha.in`, choose
**Set up Vahikosha**, type the code, and create the business and the Owner. Write down the
recovery code it shows. The setup code works once; to make a new one:

```
sudo -u vahikosha /opt/vahikosha/vahikosha-server setup-code --data-dir /var/lib/vahikosha
```

## 3. Off-site backup copies

1. Storage › Buckets › Create bucket, for example `vahikosha-backups` (Standard tier, private).
2. In the bucket, add a **retention rule** of 90 days, so copies cannot be deleted or changed early.
3. Your profile › Customer secret keys › Generate. Note the access key and secret.
4. Your namespace is shown under Tenancy details.
5. Fill in `/etc/vahikosha/offsite.env` (`sudo nano /etc/vahikosha/offsite.env`), then:

```
sudo systemctl enable --now vahikosha-offsite.timer
sudo systemctl start vahikosha-offsite.service   # copy now, to check it works
journalctl -u vahikosha-offsite.service -n 20
```

The copy job only adds files; it never deletes anything in the bucket.

## 4. The Tally connector download

The Tally page offers the connector download that you publish here.

1. Once, on your own PC: `vahikosha-connector make-release-key --out <safe folder>`. It writes the
   private release key (keep it offline, never in the repository) and prints the public key.
2. In GitHub: Settings › Secrets and variables › Actions › Variables › add `VK_RELEASE_PUBKEY`
   with the public key.
3. Actions › **Build Tally connector** › Run workflow. Download the `vahikosha-connector.exe` it builds.
4. Sign it on your PC:
   `vahikosha-connector sign-release --key <release.key> --file vahikosha-connector.exe --version 0.1.0 --url https://app.vahikosha.in/downloads/vahikosha-connector-0.1.0.exe > connector-release.json`
5. Copy both files to the server, then:

```
sudo install -d -m 0755 /opt/vahikosha/web/downloads
sudo install -m 0644 vahikosha-connector.exe /opt/vahikosha/web/downloads/vahikosha-connector-0.1.0.exe
sudo install -m 0640 -o vahikosha -g vahikosha connector-release.json /var/lib/vahikosha/connector-release.json
```

Connectors already running pick up the new version by themselves. They check the signature
first and refuse anything not signed with your release key.

## Updating Vahikosha

```
cd ~/Vahikosha && git pull && sudo deploy/oracle/install.sh --domain app.vahikosha.in --root-domain vahikosha.in --email <your email>
```

Data, the key and the connector downloads are kept.

## Everyday checks

```
systemctl status vahikosha caddy
journalctl -u vahikosha -n 50
ls /var/lib/vahikosha/backups
```

## Restoring onto a new machine

1. Install on the new machine as above, but do not run setup in the browser.
2. `sudo systemctl stop vahikosha`
3. Copy a backup folder (from `/var/lib/vahikosha/backups` or from the bucket) to the new machine.
4. Restore it and seal its key:

```
sudo rm /etc/credstore.encrypted/vk-db-key
sudo -u vahikosha /opt/vahikosha/vahikosha-server restore --from <backup folder> --data-dir /var/lib/vahikosha --out /dev/shm/restored.key
sudo systemd-creds encrypt --name=vk-db-key /dev/shm/restored.key /etc/credstore.encrypted/vk-db-key
sudo shred -u /dev/shm/restored.key
sudo systemctl start vahikosha
```

It asks for the Owner's recovery code. Anything already in the data folder is moved aside, never
deleted. Point the DNS records at the new machine; paired devices and the Tally connector keep working.
