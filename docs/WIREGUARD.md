# Set up a WireGuard network

How to let OpnTerm reach the hosts at home or at work through a WireGuard server on that
network. What OpnTerm does with it is in [Features: Networks](FEATURES.md#networks).
Back to the [README](../README.md).

You need a WireGuard server on the network you want to reach. Usually that is the router
(OPNsense, pfSense, UniFi, MikroTik, GL.iNet and others have one built in or as a
package), or a small container such as `wg-easy` on a machine there. OpnTerm connects to
it by itself; nothing else is installed on your computer or phone, and the OpnTerm server
is not involved.

## The usual order

1. **Set up the server** on the router, as below: it gets its own key pair, a tunnel
   address such as `10.10.10.1/24` and a UDP port, usually `51820`.
2. **Add the network in OpnTerm**: Settings > Networks > Add network > **Create new**
   (on Android: ⋮ > Networks > Add network). Fill in:
   - **Router address**: your public address or a dynamic DNS name, and the port, such
     as `home.example.net:51820`.
   - **Router public key**: the server's public key from the router's page.
   - **This device's address**: a free address in the tunnel, such as `10.10.10.2/32`.
     Each device needs its own (`10.10.10.3/32` for the next one, and so on).
   - **Reaches**: the networks behind the router, such as `192.168.1.0/24`.
   - **DNS** (optional): a name server on that network, such as `192.168.1.1`, so
     names like `nas.lan` work.
3. **Add this device to the router.** OpnTerm makes a key for this device and shows
   **Add this device to your router**: the device's public key, its address and a
   `[Peer]` block, with Copy and a QR code. On the router, add a peer with that public
   key and the device's address as its only allowed IP (`10.10.10.2/32`). The private
   key never leaves the device, and the router never needs it.
4. **Test**: Settings > Networks > Test checks the handshake and, if you pick a host,
   a connection to it. Then set hosts or folders to the network (host editor >
   Advanced > Network).

Your other devices get the network through sync (in a server workspace). Each makes its
own key the first time and asks for its own address; add each one to the router as its
own peer.

If the router hands you a ready `.conf` file or QR code instead, use **Import .conf**
(or **Scan QR code** on Android). A private key in that file is used on that device
only; your other devices still make their own.

## OPNsense

WireGuard is built into OPNsense (since 24.1).

1. **VPN > WireGuard > Instances**: add an instance. Give it a name, generate its key
   pair, set the listen port (`51820`) and the tunnel address (`10.10.10.1/24`). Copy
   its **public key** for OpnTerm.
2. On the **General** tab, tick **Enable WireGuard** and apply.
3. **Firewall > Rules > WAN**: allow UDP to "This Firewall" on port `51820`.
4. **Firewall > Rules > WireGuard (Group)**: allow traffic from the tunnel network
   (`10.10.10.0/24`) to the networks OpnTerm should reach (`LAN net`).
5. Add the network in OpnTerm (above), then **VPN > WireGuard > Peers**: add a peer with
   the device's **public key** from OpnTerm, **Allowed IPs** = the device's address
   (`10.10.10.2/32`), and your instance selected. Apply.

## pfSense

1. **System > Package Manager > Available Packages**: install **WireGuard**.
2. **VPN > WireGuard > Tunnels**: add a tunnel. Enable it, set the listen port
   (`51820`), generate its keys and set the interface address (`10.10.10.1/24`). Copy
   its **public key** for OpnTerm.
3. **VPN > WireGuard > Settings**: tick **Enable WireGuard** and save.
4. **Firewall > Rules > WAN**: pass UDP to "WAN address" on port `51820`.
5. **Firewall > Rules > WireGuard**: pass traffic from the tunnel network
   (`10.10.10.0/24`) to the networks OpnTerm should reach.
6. Add the network in OpnTerm (above), then **VPN > WireGuard > Peers**: add a peer on
   your tunnel with the device's **public key** from OpnTerm and **Allowed IPs** = the
   device's address (`10.10.10.2/32`). Leave the endpoint empty (dynamic: the device
   connects from wherever it is). Save and apply.

## wg-easy

[`wg-easy`](https://github.com/wg-easy/wg-easy) runs WireGuard with a web page in a
container on a machine on your network. Forward UDP port `51820` on your router to that
machine.

`wg-easy` makes each client's key pair itself, so here the order is the other way
round:

1. In the `wg-easy` web page, add a client for each device (one per device: a key used
   on two devices at once makes the server switch between them).
2. Download its configuration, or show its QR code.
3. In OpnTerm, **Import .conf** and choose the file (or, on Android, **Scan QR code**).
   OpnTerm uses the key in the file on that device only.

`wg-easy` keeps a copy of each client's private key on the machine it runs on. If you
would rather the key never leave the device, use the router's own WireGuard server, or
a plain one as below.

By default `wg-easy` gives clients `0.0.0.0/0` as their allowed IPs. That works: hosts
set to the network go through it, everything else is unaffected. To keep the tunnel to
your home network only, set the allowed IPs to it (such as `192.168.1.0/24`) in
`wg-easy`'s settings before you download the file.

## Any other WireGuard server

Anything that speaks WireGuard works, from a Linux box with `wg-quick` to a MikroTik or
UniFi router. Add the server's details with **Create new**, then add the `[Peer]` block
OpnTerm shows to the server. On Linux, append it to `/etc/wireguard/wg0.conf` and run
`wg syncconf wg0 <(wg-quick strip wg0)`, or add it at once with
`wg set wg0 peer <public key> allowed-ips 10.10.10.2/32`.

## When it does not connect

- **"No handshake with ... after 10 s"**: the router did not answer. Check the router
  address and port, that the WAN rule (or port forward) lets UDP in, and that this
  device's public key is on the router as a peer.
- **Handshake works, host does not**: check that the router's firewall lets the tunnel
  network reach the host, that the host's network is in **Reaches**, and that the host
  sends its replies through the router (its default gateway).
- **A name does not resolve**: give the network a DNS server on that network, or use
  the host's address.
- **Works away, not at home**: with "Use this network: Only when away" OpnTerm tries
  the host directly first; at home that should succeed. If your router does not allow
  connections to its own WAN address from inside (NAT reflection), a network used
  "Always" fails at home; use "Only when away".
