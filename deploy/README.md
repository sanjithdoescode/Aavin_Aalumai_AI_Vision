# Deployment files

Follow [Live deployment](../README.md#live-deployment) for host setup and [Release and validation](../RELEASE.md) for production qualification.

| File | Use |
| --- | --- |
| [aavin-vision.service](aavin-vision.service) | systemd template for the Rust server. Adapt the user, group and installation paths for the target host. |
| [.env.example](../.env.example) | Reference for site variables, including the camera, model and data directories. |
| [nginx-aavin-vision.conf](nginx-aavin-vision.conf) | nginx TLS reverse proxy template. |
| [Caddyfile](Caddyfile) | Caddy TLS reverse proxy template. |
| [Aavin-Vision-AI.desktop](Aavin-Vision-AI.desktop) | Optional Linux dashboard shortcut. Adapt its executable, working directory and icon paths. |
| [CCTV network specification](../docs/cctv_network_spec/Aavin_Aalumai_CCTV_Network_Spec.pdf) | Camera, cabling and network requirements for site commissioning. |
