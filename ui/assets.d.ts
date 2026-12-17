// Images imported from TypeScript: Vite gives back the address it serves them at.
declare module '*.png' {
    const url: string;
    export default url;
}
