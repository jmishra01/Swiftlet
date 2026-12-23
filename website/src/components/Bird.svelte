<script>
	/** @type {{ class?: string }} */
	let { class: className } = $props();
	const id = $props.id();
</script>

<!-- Traced from images/Swiftlet-Icon.png -->
<svg class={className} viewBox="176 338 720 858" aria-hidden="true">
	<defs>
		<linearGradient id="{id}-far" x1="0" y1="0" x2="0.6" y2="1">
			<stop offset="0.1" stop-color="#00c8ff" />
			<stop offset="1" stop-color="#0050ff" />
		</linearGradient>
		<linearGradient id="{id}-near" x1="0" y1="0.4" x2="1" y2="0.6">
			<stop offset="0" stop-color="#0062ff" />
			<stop offset="1" stop-color="#00a2ff" />
		</linearGradient>
		<linearGradient id="{id}-low" x1="1" y1="0" x2="0" y2="1">
			<stop offset="0" stop-color="#003be0" />
			<stop offset="1" stop-color="#0066ff" />
		</linearGradient>
	</defs>
	<path fill="url(#{id}-far)" d="M240 343C450 350 640 440 690 614L720 640L630 700L513 665C455 530 370 420 240 343Z" />
	<path
		class="body"
		d="M602 682C665 655 680 590 770 589C808 589 832 606 845 626C865 629 880 636 892 646C850 646 800 672 775 730C738 838 665 925 536 957C485 1055 385 1140 263 1192C345 1130 395 1075 424 1006L560 860L670 720Z"
	/>
	<path fill="url(#{id}-low)" d="M487 797L670 720C640 875 550 965 424 1006C380 1027 330 1042 281 1052C375 990 445 910 487 797Z" />
	<path fill="url(#{id}-near)" d="M180 768C285 685 410 662 513 665C580 670 630 692 670 720C605 812 545 806 487 797C385 757 295 740 180 768Z" />
	<path class="eye" d="M772 638Q791 616 811 638Q791 660 772 638Z" />
</svg>

<style>
	.body {
		fill: var(--bird);
	}
	.eye {
		fill: var(--bird-eye);
	}
</style>
