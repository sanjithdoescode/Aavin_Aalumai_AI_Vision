# Repository scripts

Run these commands from the repository root. For site setup and safety checks, follow the [deployment guide](../deploy/README.md) and [release procedure](../RELEASE.md).

| Script | Purpose |
| --- | --- |
| [install_dependencies.sh](install_dependencies.sh) | Create the Linux Python environment for GPU, headless, or desktop use. |
| [launch_dashboard.sh](launch_dashboard.sh) | Launch the Rust server and dashboard. The [root launcher](../launch_dashboard.sh) forwards to this script for installed services and shortcuts. |
| [launch_webcam_test.sh](launch_webcam_test.sh) | Run the standalone desktop inspection preview. |
| [system_doctor.sh](system_doctor.sh) | Diagnose and repair a setup on a maintenance host. Read the [troubleshooting notes](../README.md#troubleshooting) before running it. |
| [backup_and_cutover.sh](backup_and_cutover.sh) | Back up or restore inspection data and prepare an existing site for cutover. |
| [verify_release_readiness.sh](verify_release_readiness.sh) | Run local software checks and, with `--with-gpu`, hardware qualification. |
| [render_launch_video.sh](render_launch_video.sh) | Render the [launch video project](../aavin_launch_video/) into its `out/` directory. |
